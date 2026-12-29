//! A worker host's `clear_below_gb` from `yard.toml`, applied to the reading
//! each heartbeat stores: unset, the worker's value; set, the configured one,
//! also after a reload.

use super::*;
use crate::gauges::{DiskGauge, Gauges};

/// A reading of `free_gb` on the lanes disk, floor 20 GB, with `clear_below_gb`
/// as the worker reports it.
fn reading(free_gb: u64, clear_below_gb: u64) -> Gauges {
    Gauges {
        disks: vec![DiskGauge {
            path: "worktrees".to_string(),
            free_gb,
            min_free_gb: 20,
            lanes: true,
            unreadable: false,
        }],
        clear_below_gb,
        ..Default::default()
    }
}

fn beat_with(seq: u64, gauges: Gauges) -> String {
    Message::Heartbeat {
        seq,
        running: 0,
        gauges: Some(gauges),
        guards: None,
    }
    .line()
}

/// The lane host's config, with `clear_below_gb` set in `yard.toml` when `set`.
fn config_setting(dir: &Path, listen: &str, set: Option<u64>) -> Config {
    let file = dir.join("yardd.token");
    std::fs::write(&file, TOKEN).unwrap();
    let key = set.map_or(String::new(), |gb| format!("clear_below_gb = {gb}\n"));
    let text = crate::config::testing::full("yard.db")
        .replacen(
            "builds = 1\n",
            &format!("builds = 1\nworker_token = {file:?}\n{key}"),
            1,
        )
        .replacen(
            "backup_keep = 6\n",
            &format!("backup_keep = 6\nworker_listen = \"{listen}\"\n"),
            1,
        );
    Config::parse(&text, dir).unwrap()
}

#[test]
fn a_worker_hosts_stored_reading_takes_yard_toml_s_clear_below_gb_across_a_reload() {
    let dir = crate::testing::temp_path("listen-clear-below");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    crate::testing::remove_at_exit(&dir);
    let tcp = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = tcp.local_addr().unwrap().to_string();
    let live = crate::config::Live::from(config_setting(&dir, &addr, None));
    let shared = Arc::new(Shared::new(1));
    let listener = serving(live.clone(), shared.clone());
    std::thread::spawn(move || listener.serve(tcp));
    let (mut stream, mut reader, line) = link(&addr, TOKEN);
    assert!(line.contains("registered"), "{line}");

    // Unset: the worker's 30 GB applies, and 50 GB free is not below it.
    stream
        .write_all(beat_with(1, reading(50, 30)).as_bytes())
        .unwrap();
    let ack = reply(&mut reader, "heartbeat_ack to the first reading");
    assert!(ack.contains("heartbeat_ack"), "{ack}");
    wait_until("the worker's reading to be stored", || {
        shared.slots("lane-host").gauges().is_some()
    });
    let stored = shared.slots("lane-host").gauges().unwrap();
    assert_eq!(stored.clear_below_gb, 30);
    assert!(!stored.below_clear());

    // Reload with 65 GB: the next heartbeat stores 65, and 50 GB free is below it.
    live.replace(config_setting(&dir, &addr, Some(65)), live.file());
    stream
        .write_all(beat_with(2, reading(50, 30)).as_bytes())
        .unwrap();
    let ack = reply(&mut reader, "heartbeat_ack after the reload");
    assert!(ack.contains("heartbeat_ack"), "{ack}");
    wait_until("the reload's 65 GB to be stored", || {
        shared
            .slots("lane-host")
            .gauges()
            .is_some_and(|gauges| gauges.clear_below_gb == 65)
    });
    assert!(shared.slots("lane-host").gauges().unwrap().below_clear());
    let _ = std::fs::remove_dir_all(&dir);
}
