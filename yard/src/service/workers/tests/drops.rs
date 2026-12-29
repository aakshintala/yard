//! Every connection the worker listener drops or refuses leaves one line in
//! yardd's log naming the peer and the reason (t-825; contracts.md,
//! "Dropped connections").

use super::*;
use crate::service::drops::{Drops, WINDOW};
use crate::types::Timestamp;
use std::sync::atomic::AtomicI64;

/// 2026-12-15T10:00:00Z, where a test's clock starts.
const START: i64 = 1_797_328_800_000;

/// A listener on a fresh loopback port whose drops are written by `drops`:
/// its dir, its address, its shared state and its count of unregistered
/// places.
fn watched(name: &str, drops: Drops) -> (PathBuf, String, Arc<Shared>, Arc<AtomicUsize>) {
    watched_within(name, drops, REGISTER_TIMEOUT)
}

/// [`watched`], giving a peer `register_timeout` to send its register.
fn watched_within(
    name: &str,
    drops: Drops,
    register_timeout: Duration,
) -> (PathBuf, String, Arc<Shared>, Arc<AtomicUsize>) {
    let dir = crate::testing::temp_path(&format!("listen-drops-{name}"));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    crate::testing::remove_at_exit(&dir);
    let tcp = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = tcp.local_addr().unwrap().to_string();
    let mut shared = Shared::new(1);
    shared.drops = drops;
    let shared = Arc::new(shared);
    let mut settings = config(&dir, &addr, TOKEN);
    settings.hosts.insert(
        "second-host".to_string(),
        settings.hosts["lane-host"].clone(),
    );
    let listener = Listener {
        config: settings.into(),
        yard: PathBuf::from("yard"),
        shared: shared.clone(),
        silence: SILENCE,
        register_timeout,
    };
    let open = Arc::new(AtomicUsize::new(0));
    let counting = open.clone();
    std::thread::spawn(move || listener.serve_counting(tcp, counting));
    (dir, addr, shared, open)
}

/// The lines whose reason starts with `reason`.
fn lines_of(shared: &Shared, reason: &str) -> Vec<String> {
    let head = format!("yardd: dropped 127.0.0.1: {reason}");
    let lines = shared.drops.lines();
    lines.into_iter().filter(|l| l.starts_with(&head)).collect()
}

/// A peer that connects and closes without a word, once yardd has closed
/// its side: by then the drop is noted.
fn connect_and_close(addr: &str) {
    let mut stream = connect(addr);
    stream.shutdown(std::net::Shutdown::Write).unwrap();
    let mut byte = [0_u8; 1];
    assert_eq!(stream.read(&mut byte).unwrap(), 0);
}

/// One past the cap of unregistered connections is closed unanswered at
/// once; the idle ones are closed once the register time is up. Each drop is
/// logged, and the sixteen timeouts of one peer make one line.
#[test]
fn another_host_registers_while_cleanup_waits_for_a_worktree_removal() {
    let (dir, addr, shared, _) = watched("independent-cleanup", Drops::default());
    let config = config(&dir, &addr, TOKEN);
    let store = store_of(&config);
    let ticket = crate::store::testing::ticket(&store, "left behind", &[]).id;
    store
        .append_event(ticket, "placed", &serde_json::json!({"host":"lane-host"}))
        .unwrap();
    store
        .append_event(ticket, "parked", &serde_json::json!({"reason":"host_lost"}))
        .unwrap();
    let mut first = connect(&addr);
    first
        .write_all(register_line("lane-host", TOKEN, VERSION, BUILD).as_bytes())
        .unwrap();
    let mut reader = BufReader::new(first.try_clone().unwrap());
    assert!(reply(&mut reader, "first registration").contains("registered"));
    let removal = reply(&mut reader, "worktree removal");
    assert!(removal.contains("remove_worktree"), "{removal}");
    let mut second = connect(&addr);
    second
        .write_all(register_line("second-host", TOKEN, VERSION, BUILD).as_bytes())
        .unwrap();
    let mut second_reader = BufReader::new(second.try_clone().unwrap());
    assert!(reply(&mut second_reader, "second registration").contains("registered"));
    wait_until("second host connected", || {
        shared.workers.get("second-host").is_some()
    });
    assert!(shared.workers.get("lane-host").is_none());
}

#[test]
fn idle_peers_are_capped_and_closed_once_the_register_time_is_up() {
    // The idle peers are all connected and counted, then the one over the
    // cap is refused, within this: the listener takes each at once.
    let within = Duration::from_millis(300);
    let (dir, addr, shared, open) = watched_within("idle", Drops::default(), within);
    let idle: Vec<TcpStream> = (0..MAX_UNREGISTERED)
        .map(|_| TcpStream::connect(&addr).unwrap())
        .collect();
    // Let the listener take every idle one before the next arrives.
    wait_until("the listener to take a place for every idle peer", || {
        open.load(Ordering::SeqCst) == MAX_UNREGISTERED
    });
    let started = Instant::now();
    let mut over = TcpStream::connect(&addr).unwrap();
    over.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
    let mut byte = [0_u8; 1];
    assert!(matches!(over.read(&mut byte), Ok(0) | Err(_)));
    assert!(started.elapsed() < Duration::from_secs(2));
    let capped = format!("{MAX_UNREGISTERED} connections are open unregistered");
    assert_eq!(
        lines_of(&shared, &capped).len(),
        1,
        "{:?}",
        shared.drops.lines()
    );
    for mut stream in idle {
        stream.set_read_timeout(Some(within * 2)).unwrap();
        assert_eq!(stream.read(&mut byte).unwrap(), 0);
    }
    assert!(started.elapsed() < within + Duration::from_secs(2));
    let quiet = lines_of(&shared, "sent no whole register within 0.3 s");
    assert_eq!(
        quiet,
        ["yardd: dropped 127.0.0.1: sent no whole register within 0.3 s"]
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// A first line that is not JSON is refused with the parse error, which the
/// log names too.
#[test]
fn a_malformed_register_is_refused_with_its_reason() {
    let (dir, addr, shared, _) = watched("malformed", Drops::default());
    let mut stream = connect(&addr);
    stream.write_all(b"{not json\n").unwrap();
    let mut reader = BufReader::new(stream);
    let line = reply(&mut reader, "refusal of the malformed line");
    assert!(line.contains("\"type\":\"refused\""), "{line}");
    assert!(line.contains("malformed register: "), "{line}");
    let mut rest = String::new();
    assert_eq!(reader.read_line(&mut rest).unwrap(), 0, "{rest}");
    assert_eq!(lines_of(&shared, "malformed register: ").len(), 1);
    let _ = std::fs::remove_dir_all(&dir);
}

/// A peer that closes before its register is logged at once; a second time
/// within the window is only counted, and the line after the window says
/// how many were.
#[test]
fn a_peer_that_closes_unregistered_is_logged_once_a_window_then_counted() {
    let at = Arc::new(AtomicI64::new(START));
    let read = at.clone();
    let drops = Drops::with_clock(move || Timestamp(read.load(Ordering::SeqCst)));
    let (dir, addr, shared, _) = watched("closed", drops);
    let closed = "yardd: dropped 127.0.0.1: closed before sending a register";
    connect_and_close(&addr);
    assert_eq!(shared.drops.lines(), [closed]);
    at.fetch_add(1_000, Ordering::SeqCst);
    connect_and_close(&addr);
    assert_eq!(shared.drops.lines(), [closed]);
    at.fetch_add(WINDOW.as_millis() as i64, Ordering::SeqCst);
    connect_and_close(&addr);
    let counted = format!("{closed} (1 more since 2026-12-15T10:00:00Z)");
    assert_eq!(shared.drops.lines(), [closed.to_string(), counted]);
    let _ = std::fs::remove_dir_all(&dir);
}

/// A register refused, before or after its token is proven, names the host
/// it gave after the address.
#[test]
fn a_refused_register_names_its_host() {
    let (dir, addr, shared, _) = watched("refused", Drops::default());
    let answer = register(&addr, "lane-host", "not-the-token-of-the-lane-host-xx");
    assert!(answer.contains("\"type\":\"refused\""), "{answer}");
    let (_held, _reader, first) = link(&addr, TOKEN);
    assert!(first.contains("\"type\":\"registered\""), "{first}");
    let (_, mut again, second) = link(&addr, TOKEN);
    assert!(second.contains("already connected"), "{second}");
    let mut rest = String::new();
    assert_eq!(again.read_line(&mut rest).unwrap(), 0, "{rest}");
    let lines = shared.drops.lines();
    let named = "yardd: dropped 127.0.0.1 (lane-host): ";
    assert_eq!(lines.len(), 2, "{lines:?}");
    assert!(lines.iter().all(|l| l.starts_with(named)), "{lines:?}");
    let already = format!("{named}a worker for lane-host is already connected");
    assert_eq!(lines[1], already);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn unconfigured_names_share_one_refusal_window() {
    let at = Arc::new(AtomicI64::new(START));
    let read = at.clone();
    let drops = Drops::with_clock(move || Timestamp(read.load(Ordering::SeqCst)));
    let (dir, addr, shared, _) = watched("unknown-names", drops);
    for i in 0..2048 {
        assert!(register(&addr, &format!("unconfigured-{i}"), TOKEN).contains("refused"));
    }
    let lines = shared.drops.lines();
    assert_eq!(lines.len(), 1);
    assert!(lines[0].contains("unconfigured-0"));
    at.fetch_add(WINDOW.as_millis() as i64, Ordering::SeqCst);
    connect_and_close(&addr);
    let lines = shared.drops.lines();
    assert!(
        lines
            .iter()
            .any(|line| line.contains("unconfigured-0") && line.contains("2047 more since"))
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn configured_hosts_and_unconfigured_names_have_separate_windows() {
    let (dir, addr, shared, _) = watched("configured-windows", Drops::default());
    for host in ["lane-host", "second-host", "unconfigured"] {
        for _ in 0..2 {
            assert!(
                register(&addr, host, "incorrect-token-for-the-worker-000").contains("refused")
            );
        }
    }
    let lines = shared.drops.lines();
    assert_eq!(lines.len(), 3, "{lines:?}");
    for host in ["lane-host", "second-host", "unconfigured"] {
        assert_eq!(
            lines
                .iter()
                .filter(|line| line.contains(&format!("({host})")))
                .count(),
            1,
            "{lines:?}"
        );
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn review_refusal_reasons_have_their_own_windows() {
    let (dir, addr, shared, _) = watched("review-windows", Drops::default());
    assert!(register(&addr, "unconfigured", TOKEN).contains("refused"));
    assert!(register_review(&addr, TOKEN).contains("refused"));
    let token = review_token(&dir, &addr);
    assert!(register_review(&addr, &token).contains("trust-on"));
    let lines = shared.drops.lines();
    assert_eq!(lines.len(), 3, "{lines:?}");
    assert!(
        lines
            .iter()
            .any(|line| line.contains("(unconfigured)") && line.contains("not in yard.toml")),
        "{lines:?}"
    );
    assert!(
        lines
            .iter()
            .any(|line| line.contains("(worker:review)")
                && line.contains("no live review worker token")),
        "{lines:?}"
    );
    assert!(
        lines
            .iter()
            .any(|line| line.contains("(worker:review)") && line.contains("review trust is off")),
        "{lines:?}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// A partial register line followed by end of stream closes unanswered, and
/// is logged as a close before a register.
#[test]
fn a_partial_register_then_eof_closes_unanswered() {
    let (dir, addr, shared, _) = watched("partial", Drops::default());
    let mut stream = connect(&addr);
    stream.write_all(b"{\"type\":\"regi").unwrap();
    stream.shutdown(std::net::Shutdown::Write).unwrap();
    let mut rest = String::new();
    assert_eq!(stream.read_to_string(&mut rest).unwrap(), 0, "{rest}");
    assert_eq!(
        lines_of(&shared, "closed before sending a register").len(),
        1
    );
    let _ = std::fs::remove_dir_all(&dir);
}
