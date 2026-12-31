//! A store for the app's live test (t-345, app.md): the app's tests start `yardd` on it and read
//! and write through the app's own client. Built and run by `app/src/live_tests.rs`; the app
//! shares no crate with `yardd`, so it sets up its store only through this program.
//!
//! `app_store <dir> <port>` writes `<dir>/yard.toml` (the example config, with the console on
//! `127.0.0.1:<port>` and a passkey set up for `http://localhost:<port>`), opens the store, signs
//! the owner in and issues flywheel a role token. It prints two lines: the session token the app
//! sends as its bearer token, and the role token `yard post` sends as flywheel, which changes the
//! store while `yardd` runs (`yardd` is then its one writer). `app_store <dir> pause` changes
//! the stored pause only while the daemon is stopped, for the app's recovery journey, and
//! `app_store <dir> page <name> <file>` keeps a page as flywheel then: `yardd` takes any caller
//! under its own uid for admin, which may keep no page.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use yard::StoreConfig;
use yard::config::Config;
use yard::ports::clock::SystemClock;
use yard::service::actor::{self, Kind};
use yard::service::owner::sha256_hex;
use yard::store::{NewToken, Store};
use yard::types::Timestamp;

const DAY_MS: i64 = 86_400_000;

/// A throwaway signing key: the fake Apple service needs no real account or credential.
#[cfg(feature = "app-live-tests")]
fn push_settings(dir: &Path) -> String {
    use base64::Engine as _;
    use std::os::unix::fs::PermissionsExt as _;
    let der = ring::signature::EcdsaKeyPair::generate_pkcs8(
        &ring::signature::ECDSA_P256_SHA256_FIXED_SIGNING,
        &ring::rand::SystemRandom::new(),
    )
    .unwrap();
    let body = base64::engine::general_purpose::STANDARD.encode(der.as_ref());
    let path = dir.join("test-push.p8");
    std::fs::write(
        &path,
        format!("-----BEGIN PRIVATE KEY-----\n{body}\n-----END PRIVATE KEY-----\n"),
    )
    .unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
    format!(
        "apns_key_file = {:?}\napns_key_id = \"KEY123\"\napns_team_id = \"TEAM456\"\napns_topic = \"dev.yard.app\"\n",
        path.display().to_string()
    )
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let [dir, action] = &args[..]
        && action == "pause"
    {
        let store = open(Path::new(dir));
        store
            .pause_as_owner("Changed while down")
            .expect("the pause is stored");
        return;
    }
    if let [dir, action, name, file] = &args[..]
        && action == "page"
    {
        let page = std::fs::read_to_string(file).expect("the page");
        open(Path::new(dir))
            .put_live_page(name, &page, "flywheel")
            .expect("the page is kept");
        return;
    }
    let [dir, port] = &args[..] else {
        eprintln!("usage: app_store <dir> <port>");
        std::process::exit(2);
    };
    let (session, role) = seed(Path::new(dir), port);
    println!("{session}\n{role}");
}

/// The config `yardd` runs on: the example's, on one host with no worker, its console on
/// loopback with a passkey set up for `localhost`, so it takes writes.
fn config_text(port: &str) -> String {
    let briefs = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("briefs");
    let text = include_str!("../yard.example.toml")
        .replace("worker_token = \"keys/lane-host.token\"\n", "")
        .replace("worker_listen = \"100.64.0.1:7879\"\n", "")
        .replace(
            "briefs = \"briefs\"",
            &format!("briefs = {:?}", briefs.display().to_string()),
        );
    format!(
        "{text}\n[console]\nlisten = \"127.0.0.1:{port}\"\nrp_id = \"localhost\"\n\
         origin = \"http://localhost:{port}\"\n"
    )
}

fn open(dir: &Path) -> Store {
    let text = std::fs::read_to_string(dir.join("yard.toml")).expect("the config");
    let config = Config::parse(&text, dir).expect("the config parses");
    Store::open_configured(&config, Arc::new(SystemClock)).expect("the store opens")
}

/// Writes the config and the store, signs the owner in and issues flywheel a token: the
/// session token and the role token.
fn seed(dir: &Path, port: &str) -> (String, String) {
    for sub in ["clones", "worktrees", "jobs", "tmp", "backups"] {
        std::fs::create_dir_all(dir.join(sub)).expect("the store's directories");
    }
    std::fs::write(dir.join("yard.toml"), config_text(port)).expect("the config is written");
    #[cfg(feature = "app-live-tests")]
    {
        let settings = push_settings(dir);
        let mut text = std::fs::read_to_string(dir.join("yard.toml")).unwrap();
        text.push_str(&settings);
        std::fs::write(dir.join("yard.toml"), text).unwrap();
    }
    let store = open(dir);
    // A passkey enrolled as the console's enrolment leaves it, then a session on it: what
    // signing in with that passkey would leave.
    let expires = Timestamp(store.now().0 + DAY_MS);
    store
        .new_enrolment("live-code", "live test", expires, "owner")
        .expect("an enrolment");
    let credential = store
        .finish_enrolment("live-code", "live-credential", "{}", 0)
        .expect("the enrolment finishes")
        .expect("the enrolment was waiting");
    let session = actor::generate(Kind::Role).expect("random bytes");
    store
        .new_session(&sha256_hex(session.as_bytes()), credential.id, expires)
        .expect("a session");
    // As `yard token issue --role flywheel` makes one.
    let role = actor::generate(Kind::Role).expect("random bytes");
    let new = NewToken {
        identity: "role:flywheel".into(),
        hash: actor::hash(&role),
        scope: serde_json::json!({}),
        bind_uid: None,
        ticket: None,
        claim_gen: None,
        expires_at: None,
    };
    store.issue_token(&new, "admin").expect("a role token");
    (session, role)
}
