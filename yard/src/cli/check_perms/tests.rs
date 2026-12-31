use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::sync::Arc;

use super::*;

#[test]
fn role_home_and_forbidden_group_are_reported() {
    struct RoleAccounts {
        fake: Fake,
        home: PathBuf,
        groups: Vec<u32>,
        worker_present: bool,
    }
    impl Accounts for RoleAccounts {
        fn user(&self, name: &str) -> Option<(u32, u32)> {
            self.fake.user(name)
        }
        fn group(&self, name: &str) -> Option<u32> {
            match name {
                "role-user" => Some(self.fake.gid),
                "yard-clients" => Some(3_000_000_001),
                "yard" => Some(3_000_000_002),
                "yard-worker" if self.worker_present => Some(3_000_000_003),
                _ => None,
            }
        }
        fn user_name(&self, uid: u32) -> Option<String> {
            self.fake.user_name(uid)
        }
        fn group_name(&self, gid: u32) -> Option<String> {
            Some(gid.to_string())
        }
        fn home(&self, _: &str) -> Option<PathBuf> {
            Some(self.home.clone())
        }
        fn groups(&self, _: &str) -> Option<Vec<u32>> {
            Some(self.groups.clone())
        }
    }
    let dir = temp_dir("role-checks");
    let (mut config, worker, credentials) = the_box(&dir);
    config
        .roles
        .as_mut()
        .unwrap()
        .get_mut("surveyor")
        .unwrap()
        .account = Some("role-user".into());
    let home = dir.join("role-home");
    fs::create_dir(&home).unwrap();
    mode(&home, 0o755);
    let socket = dir.join("role.sock");
    config
        .roles
        .as_mut()
        .unwrap()
        .get_mut("surveyor")
        .unwrap()
        .runner = Some(socket.clone());
    let _listener = std::os::unix::net::UnixListener::bind(&socket).unwrap();
    mode(&socket, 0o660);
    let fake = Fake::new();
    let own = fake.gid;
    let mut accounts = RoleAccounts {
        fake,
        home: home.clone(),
        groups: vec![own, 3_000_000_001, 3_000_000_002],
        worker_present: false,
    };
    let result = lines(&config, Some(&worker), &credentials, &accounts, None);
    let found = outcomes(&result);
    assert!(matches!(found["role surveyor home"], Outcome::Mismatch(_)));
    assert!(matches!(
        found["role surveyor groups"],
        Outcome::Mismatch(_)
    ));
    assert_eq!(found["role surveyor runner socket"], Outcome::Ok);
    mode(&socket, 0o600);
    mode(&home, 0o700);
    accounts.groups.pop();
    let result = lines(&config, Some(&worker), &credentials, &accounts, None);
    let found = outcomes(&result);
    assert_eq!(found["role surveyor home"], Outcome::Ok);
    assert_eq!(found["role surveyor groups"], Outcome::Ok);
    assert!(matches!(
        found["role surveyor runner socket"],
        Outcome::Mismatch(_)
    ));
    mode(&socket, 0o660);
    let result = lines(&config, Some(&worker), &credentials, &accounts, None);
    assert_eq!(
        outcomes(&result)["role surveyor runner socket"],
        Outcome::Ok
    );
    let _ = fs::remove_dir_all(&dir);
}

use crate::ports::clock::fake::FakeClock;
use crate::store::Store;
use crate::types::Timestamp;

/// Every user INSTALL.md names is this process's own user, as a test cannot
/// make others; `missing` names users that do not exist.
struct Fake {
    uid: u32,
    gid: u32,
    /// What this process's uid is called.
    name: String,
    missing: Vec<&'static str>,
}

impl Fake {
    fn new() -> Fake {
        // SAFETY: neither has preconditions.
        let (uid, gid) = unsafe { (libc::geteuid(), libc::getegid()) };
        Fake {
            uid,
            gid,
            name: YARD.to_string(),
            missing: Vec::new(),
        }
    }
}

impl Accounts for Fake {
    fn user(&self, name: &str) -> Option<(u32, u32)> {
        (!self.missing.contains(&name)).then_some((self.uid, self.gid))
    }
    fn group(&self, name: &str) -> Option<u32> {
        (name == "yard-clients").then_some(self.gid)
    }
    fn user_name(&self, uid: u32) -> Option<String> {
        (uid == self.uid).then(|| self.name.clone())
    }
    fn home(&self, _name: &str) -> Option<PathBuf> {
        None
    }
    fn groups(&self, _name: &str) -> Option<Vec<u32>> {
        None
    }
    fn group_name(&self, gid: u32) -> Option<String> {
        (gid == self.gid).then(|| "yard-clients".to_string())
    }
}

fn temp_dir(name: &str) -> PathBuf {
    let dir = crate::testing::temp_path(&format!("perms-{name}"));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    // On macOS a new file takes its directory's group, not the process's; the
    // tests expect the process's group, as on Linux.
    // SAFETY: no preconditions.
    let gid = unsafe { libc::getegid() };
    std::os::unix::fs::chown(&dir, None, Some(gid)).unwrap();
    dir
}

fn mode(path: &Path, mode: u32) {
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
}

/// A box laid out as INSTALL.md's table says: yardd's config with
/// `socket_group`, a worker token, `key_credential` and a role token file,
/// and the worker's config. Returns both configs and the credentials dir.
fn the_box(dir: &Path) -> (Config, WorkerConfig, PathBuf) {
    let text = crate::config::testing::full("store/yard.db")
        .replacen(
            "builds = 1\n",
            "builds = 1\nworker_token = \"yardd-worker.token\"\n",
            1,
        )
        .replacen(
            "[service]\n",
            "[service]\nworker_listen = \"127.0.0.1:7979\"\nsocket_group = \"yard-clients\"\n",
            1,
        )
        .replacen(
            "key_path = \"keys/agents.pem\"",
            "key_credential = \"agents.pem\"",
            1,
        )
        .replacen(
            "# token_file = \"surveyor.token\"",
            "token_file = \"surveyor.token\"",
            1,
        );
    let config = Config::parse(&text, dir).unwrap();
    let worker = WorkerConfig::parse(
        "yardd = \"127.0.0.1:7979\"\nhost = \"lane-host\"\ntoken_file = \"worker/worker.token\"\n\
         yard = \"yard\"\nstate = \"lane/jobs\"\n\
         check_tmp = \"lane/tmp\"\nclones = \"lane/clones\"\nworktrees = \"lane/worktrees\"\npath = \"/usr/bin:/bin\"\n",
        dir,
    )
    .unwrap();
    let store = dir.join("store");
    fs::create_dir_all(&store).unwrap();
    mode(&store, 0o700);
    // yardd makes the store; its mode is the store's own.
    let clock = Arc::new(FakeClock::new(Timestamp(1_000)));
    drop(Store::open(&config.database, clock).unwrap());
    for (path, bits) in [
        (&config.service.backup_dir, 0o700),
        (&config.worktrees, 0o750),
        (&worker.worktrees, 0o700),
        (&worker.bare(), 0o700),
        (&dir.join("worker"), 0o750),
    ] {
        fs::create_dir_all(path).unwrap();
        mode(path, bits);
    }
    let credentials = dir.join("credentials");
    fs::create_dir_all(&credentials).unwrap();
    mode(&credentials, 0o700);
    for (path, bits) in [
        (dir.join("yardd-worker.token"), 0o600),
        (worker.token_file.clone(), 0o400),
        (dir.join("surveyor.token"), 0o600),
    ] {
        fs::write(&path, "token").unwrap();
        mode(&path, bits);
    }
    (config, worker, credentials)
}

fn outcomes(lines: &[Line]) -> BTreeMap<String, Outcome> {
    lines
        .iter()
        .map(|line| (line.label.clone(), line.outcome.clone()))
        .collect()
}

#[test]
fn a_box_laid_out_as_install_md_says_passes_every_line() {
    let dir = temp_dir("box");
    let (config, worker, credentials) = the_box(&dir);
    let _socket = crate::service::bind(&config.service.socket, None).unwrap();
    let mut accounts = Fake::new();
    let lines = lines(&config, Some(&worker), &credentials, &accounts, None);
    // The role token's owner is no INSTALL.md user name yet.
    let role = "role token ([client] token_file)";
    assert!(
        matches!(&outcomes(&lines)[role], Outcome::Mismatch(found) if found.starts_with("yard ")),
        "{lines:#?}"
    );
    accounts.name = "yard-role-surveyor".to_string();
    // ... and with it, the other users' paths are still matched by uid.
    let lines = super::lines(&config, Some(&worker), &credentials, &accounts, None);
    for line in &lines {
        assert_eq!(line.outcome, Outcome::Ok, "{line}");
    }
    assert_eq!(exit_code(&lines), 0);
    let labels: Vec<&str> = lines.iter().map(|line| line.label.as_str()).collect();
    assert_eq!(
        labels,
        [
            "store directory",
            "store",
            "backups",
            "socket",
            "credentials source directory",
            "worktrees root (yardd's worktrees)",
            "worktrees root (the runner's)",
            "worker token (yardd's copy, host lane-host)",
            "worker token (the worker's)",
            "worker token directory",
            "worker's bare repositories",
            role,
        ]
    );
    let shown: Vec<String> = lines.iter().map(ToString::to_string).collect();
    assert!(
        shown[3].starts_with("ok    socket ") && shown[3].ends_with(": yard:yard-clients 0660"),
        "{shown:#?}"
    );
    assert!(shown[8].ends_with(": yard-worker 0400"), "{shown:#?}");
    let _ = fs::remove_dir_all(&dir);
}

/// setup.md section 8: with no `[github]` there is no key to look for, and
/// the box passes with a note.
#[test]
fn a_box_with_no_github_passes_with_a_note() {
    let dir = temp_dir("unconnected");
    let (mut config, worker, credentials) = the_box(&dir);
    config.github = None;
    fs::remove_dir_all(&credentials).unwrap();
    fs::create_dir_all(&credentials).unwrap();
    mode(&credentials, 0o700);
    let _socket = crate::service::bind(&config.service.socket, None).unwrap();
    let mut accounts = Fake::new();
    accounts.name = "yard-role-surveyor".to_string();
    let lines = lines(&config, Some(&worker), &credentials, &accounts, None);
    let note = lines.iter().find(|line| line.label == "GitHub").unwrap();
    assert_eq!(note.to_string(), "skip  GitHub: not connected yet");
    // With no App there is no key directory to check either.
    let skipped: Vec<&str> = lines
        .iter()
        .filter(|line| line.outcome != Outcome::Ok)
        .map(|line| line.label.as_str())
        .collect();
    assert_eq!(skipped, ["credentials source directory", "GitHub"]);
    assert_eq!(exit_code(&lines), 0);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_mismatch_exits_1_and_names_what_the_path_has() {
    let dir = temp_dir("mismatch");
    let (config, worker, credentials) = the_box(&dir);
    mode(&dir.join("store"), 0o755);
    mode(&worker.token_file, 0o440);
    mode(&worker.bare(), 0o750);
    // No socket either: a mismatch still decides the code.
    let lines = lines(&config, Some(&worker), &credentials, &Fake::new(), None);
    let found = outcomes(&lines);
    assert_eq!(
        found["store directory"],
        Outcome::Mismatch("yard 0755".to_string())
    );
    assert_eq!(
        found["worker token (the worker's)"],
        Outcome::Mismatch("yard 0440".to_string())
    );
    assert_eq!(
        found["worker's bare repositories"],
        Outcome::Mismatch("yard 0750".to_string())
    );
    assert!(matches!(found["socket"], Outcome::CannotCheck(_)));
    assert_eq!(exit_code(&lines), 1);
    let shown = lines[0].to_string();
    assert!(
        shown.starts_with("FAIL  store directory ")
            && shown.ends_with(": yard 0755, expected yard 0700"),
        "{shown}"
    );
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_socket_with_the_wrong_group_or_mode_is_a_mismatch() {
    let dir = temp_dir("socket");
    let (config, worker, credentials) = the_box(&dir);
    let _socket = crate::service::bind(&config.service.socket, None).unwrap();
    mode(&config.service.socket, 0o666);
    let lines = lines(&config, Some(&worker), &credentials, &Fake::new(), None);
    assert_eq!(
        outcomes(&lines)["socket"],
        Outcome::Mismatch("yard:yard-clients 0666".to_string())
    );
    assert_eq!(exit_code(&lines), 1);
    let _ = fs::remove_dir_all(&dir);
}

/// A regular file at the socket's path, with the socket's owner, group and
/// mode, is not a socket: the line is "cannot check", not ok.
#[test]
fn a_regular_file_at_the_socket_path_is_not_ok() {
    let dir = temp_dir("not-a-socket");
    let (config, worker, credentials) = the_box(&dir);
    fs::create_dir_all(config.service.socket.parent().unwrap()).unwrap();
    fs::write(&config.service.socket, "").unwrap();
    mode(&config.service.socket, 0o660);
    let mut accounts = Fake::new();
    accounts.name = "yard-role-surveyor".to_string();
    let lines = lines(&config, Some(&worker), &credentials, &accounts, None);
    assert!(
        matches!(&outcomes(&lines)["socket"], Outcome::CannotCheck(why) if why.contains("not a socket")),
        "{lines:#?}"
    );
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn what_cannot_be_checked_exits_2_and_says_why() {
    let dir = temp_dir("cannot");
    let (config, worker, credentials) = the_box(&dir);
    // No socket: yardd is not running.
    let lines = lines(&config, Some(&worker), &credentials, &Fake::new(), None);
    assert!(matches!(
        &outcomes(&lines)["socket"],
        Outcome::CannotCheck(_)
    ));
    let shown = lines[3].to_string();
    assert!(shown.starts_with("cannot check: socket "), "{shown}");
    let mut accounts = Fake::new();
    accounts.name = "yard-role-surveyor".to_string();
    let lines = super::lines(&config, Some(&worker), &credentials, &accounts, None);
    assert_eq!(exit_code(&lines), 2, "{lines:#?}");

    // No `yard` user: nothing of yardd's can be checked.
    accounts.missing = vec![YARD];
    let lines = super::lines(&config, Some(&worker), &credentials, &accounts, None);
    assert_eq!(
        outcomes(&lines)["store"],
        Outcome::CannotCheck("no yard user".to_string())
    );
    assert_eq!(exit_code(&lines), 2);
    let _ = fs::remove_dir_all(&dir);
}

/// A single-host install (or a Mac): no worker, no `key_credential`, no role
/// token file. Those lines are skipped and change nothing.
#[test]
fn a_single_host_install_skips_the_box_only_lines() {
    let dir = temp_dir("single");
    let text = crate::config::testing::full("store/yard.db");
    let config = Config::parse(&text, &dir).unwrap();
    let store = dir.join("store");
    fs::create_dir_all(&store).unwrap();
    mode(&store, 0o700);
    drop(Store::open(&config.database, Arc::new(FakeClock::new(Timestamp(1_000)))).unwrap());
    for (path, bits) in [
        (&config.service.backup_dir, 0o700),
        (&config.worktrees, 0o750),
    ] {
        fs::create_dir_all(path).unwrap();
        mode(path, bits);
    }
    let _socket = crate::service::bind(&config.service.socket, None).unwrap();
    // The socket's group is `yard`'s own.
    let lines = lines(&config, None, Path::new(CREDENTIALS), &Fake::new(), None);
    let found = outcomes(&lines);
    for label in [
        "credentials source directory",
        "worktrees root (the runner's)",
        "worker token (yardd's copy)",
        "worker token (the worker's)",
        "worker's bare repositories",
        "role token ([client] token_file)",
    ] {
        assert!(
            matches!(found[label], Outcome::Skipped(_)),
            "{label}: {lines:#?}"
        );
    }
    for label in ["store directory", "store", "backups", "socket"] {
        assert_eq!(found[label], Outcome::Ok, "{label}: {lines:#?}");
    }
    assert_eq!(exit_code(&lines), 0, "{lines:#?}");
    assert!(
        lines[4]
            .to_string()
            .starts_with("skip  credentials source directory ")
    );
    let _ = fs::remove_dir_all(&dir);
}

/// A role's token file the caller cannot stat is skipped, not a failure:
/// only root sees every role's file.
#[test]
fn a_role_token_file_the_caller_cannot_see_is_skipped() {
    // SAFETY: no preconditions.
    if unsafe { libc::geteuid() } == 0 {
        eprintln!("skipped: root sees every file");
        return;
    }
    let dir = temp_dir("role");
    let (mut config, worker, credentials) = the_box(&dir);
    let closed = dir.join("closed");
    fs::create_dir_all(&closed).unwrap();
    config.client.token_file = Some(closed.join("surveyor.token"));
    mode(&closed, 0o000);
    let lines = lines(&config, Some(&worker), &credentials, &Fake::new(), None);
    mode(&closed, 0o755);
    let role = outcomes(&lines)["role token ([client] token_file)"].clone();
    assert!(
        matches!(&role, Outcome::Skipped(why) if why.starts_with("cannot read its owner and mode")),
        "{role:?}"
    );
    let _ = fs::remove_dir_all(&dir);
}

/// The socket `yardd` binds is what check-perms expects of it.
#[test]
fn the_socket_yardd_binds_with_its_group_passes() {
    let dir = temp_dir("bound");
    let (mut config, worker, credentials) = the_box(&dir);
    // SAFETY: no preconditions.
    let gid = unsafe { libc::getegid() };
    let group = crate::accounts::group_name(gid).unwrap();
    config.service.socket_group = Some(group.clone());
    let _socket = crate::service::bind(&config.service.socket, Some(&group)).unwrap();
    struct Real(Fake, String);
    impl Accounts for Real {
        fn user(&self, name: &str) -> Option<(u32, u32)> {
            self.0.user(name)
        }
        fn group(&self, name: &str) -> Option<u32> {
            (name == self.1).then_some(self.0.gid)
        }
        fn user_name(&self, uid: u32) -> Option<String> {
            self.0.user_name(uid)
        }
        fn home(&self, name: &str) -> Option<PathBuf> {
            System.home(name)
        }
        fn groups(&self, name: &str) -> Option<Vec<u32>> {
            System.groups(name)
        }
        fn group_name(&self, gid: u32) -> Option<String> {
            (gid == self.0.gid).then(|| self.1.clone())
        }
    }
    let lines = lines(
        &config,
        Some(&worker),
        &credentials,
        &Real(Fake::new(), group),
        None,
    );
    assert_eq!(outcomes(&lines)["socket"], Outcome::Ok, "{lines:#?}");
    let _ = fs::remove_dir_all(&dir);
}

/// Identities 22: yardd's copy of a worker token need not exist, and the
/// worker's token sits in a directory of the worker's own.
#[test]
fn no_yardd_copy_is_skipped_and_the_worker_token_directory_is_the_workers() {
    let dir = temp_dir("token-dir");
    let (config, worker, credentials) = the_box(&dir);
    fs::remove_file(dir.join("yardd-worker.token")).unwrap();
    mode(&dir.join("worker"), 0o755);
    let found = outcomes(&lines(
        &config,
        Some(&worker),
        &credentials,
        &Fake::new(),
        None,
    ));
    assert!(
        matches!(
            &found["worker token (yardd's copy, host lane-host)"],
            Outcome::Skipped(_)
        ),
        "{found:#?}"
    );
    assert_eq!(
        found["worker token directory"],
        Outcome::Mismatch("yard 0755".to_string())
    );
    let _ = fs::remove_dir_all(&dir);
}

/// A Mac home laid out as identities.md section 3 says, one role included.
struct Home {
    dir: PathBuf,
    config: Config,
    worker: WorkerConfig,
    credentials: PathBuf,
    accounts: HomeAccounts,
    _sockets: [std::os::unix::net::UnixListener; 2],
}

struct HomeAccounts {
    fake: Fake,
    home: PathBuf,
    groups: Vec<u32>,
    /// `yard`'s uid, when it is not the one the test's files have.
    yard: Option<u32>,
}

const EVERYONE: u32 = 3_000_000_004;
const STAFF: u32 = 3_000_000_005;

impl Accounts for HomeAccounts {
    fn user(&self, name: &str) -> Option<(u32, u32)> {
        let (uid, gid) = self.fake.user(name)?;
        match name {
            YARD => Some((self.yard.unwrap_or(uid), gid)),
            _ => Some((uid, gid)),
        }
    }
    fn group(&self, name: &str) -> Option<u32> {
        match name {
            "role-user" | "yard-clients" => Some(self.fake.gid),
            "staff" => Some(STAFF),
            _ => None,
        }
    }
    fn user_name(&self, uid: u32) -> Option<String> {
        self.fake.user_name(uid)
    }
    fn group_name(&self, gid: u32) -> Option<String> {
        match gid {
            STAFF => Some("staff".to_string()),
            EVERYONE => Some("everyone".to_string()),
            _ => Some("yard-clients".to_string()),
        }
    }
    fn home(&self, _: &str) -> Option<PathBuf> {
        Some(self.home.clone())
    }
    fn groups(&self, _: &str) -> Option<Vec<u32>> {
        Some(self.groups.clone())
    }
}

fn mac_home(name: &str) -> Home {
    let dir = temp_dir(name);
    let (mut config, worker, credentials) = the_box(&dir);
    let home = dir.join("role-home");
    let folder = dir.join("run");
    for (path, bits) in [(&home, 0o700), (&folder, 0o750)] {
        fs::create_dir(path).unwrap();
        mode(path, bits);
    }
    let role = config.roles.as_mut().unwrap().get_mut("surveyor").unwrap();
    role.account = Some("role-user".into());
    role.runner = Some(folder.join("r.sock"));
    let role_socket = std::os::unix::net::UnixListener::bind(folder.join("r.sock")).unwrap();
    mode(&folder.join("r.sock"), 0o660);
    let socket = crate::service::bind(&config.service.socket, None).unwrap();
    let key = credentials.join("agents.pem");
    fs::write(&key, "key").unwrap();
    mode(&key, 0o400);
    fs::write(dir.join("surveyor.token"), "token").unwrap();
    let mut fake = Fake::new();
    // Only the role token's owner is read by name.
    fake.name = "yard-role-surveyor".to_string();
    let groups = vec![fake.gid, EVERYONE];
    Home {
        accounts: HomeAccounts {
            fake,
            home,
            groups,
            yard: None,
        },
        dir,
        config,
        worker,
        credentials,
        _sockets: [role_socket, socket],
    }
}

impl Home {
    /// The lines that are not ok, with `listed` the paths `ls -le` shows an
    /// access list on.
    fn faults(&self, listed: &[PathBuf]) -> Vec<String> {
        let access_list = |path: &Path| Ok(listed.iter().any(|at| at == path));
        lines(
            &self.config,
            Some(&self.worker),
            &self.credentials,
            &self.accounts,
            Some(&access_list),
        )
        .iter()
        .filter(|line| line.outcome != Outcome::Ok)
        .map(|line| format!("{}: {:?}", line.label, line.outcome))
        .collect()
    }
}

#[test]
fn a_mac_home_is_checked_in_full() {
    let mut home = mac_home("mac-home");
    assert_eq!(home.faults(&[]), Vec::<String>::new());

    let key = home.credentials.join("agents.pem");
    assert_eq!(
        home.faults(std::slice::from_ref(&key)),
        [r#"key agents.pem: Mismatch("an access list")"#]
    );

    // The keys' folder is `yard`'s: one that another account owns, as a
    // box's root does, is wrong.
    home.accounts.yard = Some(3_000_000_009);
    let faults = home.faults(&[]);
    assert!(
        faults.contains(
            &r#"credentials source directory: Mismatch("yard-role-surveyor 0700")"#.to_string()
        ),
        "{faults:#?}"
    );
    home.accounts.yard = None;

    home.accounts.groups.push(STAFF);
    let faults = home.faults(&[]);
    assert_eq!(faults.len(), 1, "{faults:#?}");
    assert!(
        faults[0].starts_with("role surveyor groups: Mismatch(") && faults[0].contains("staff"),
        "{faults:#?}"
    );
    let _ = fs::remove_dir_all(&home.dir);
}
