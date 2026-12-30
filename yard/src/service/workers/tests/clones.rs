//! The orders to clone and remove a repo on a host (t-3131).

use super::*;
use crate::service::workers::clones::{HostAnswer, clone_on, remove_on};

const REPO: &str = "example/widgets";

#[test]
fn a_host_of_another_version_or_none_gets_a_plain_answer_and_no_order() {
    let (_dir, addr, shared, _config) = issued_listener("clone-version", true);
    let absent = HostAnswer::NotConnected("host lane-host is not connected".to_string());
    assert_eq!(clone_on(&shared.workers, "lane-host", REPO), Ok(absent));
    for (version, build) in [
        ("0.0.1+0000000a", "0000000a"),
        ("9.0.0+ffffffff", "ffffffff"),
    ] {
        register_as(&addr, "lane-host", TOKEN, version, build);
        let refused = HostAnswer::NotConnected(format!(
            "host lane-host is not connected: worker build {build} ({version}) is not \
             yardd's {BUILD} ({VERSION}): upgrade the worker"
        ));
        wait_until("the refused worker noted", || {
            shared
                .workers
                .sent("lane-host")
                .is_some_and(|sent| sent.build.as_deref() == Some(build))
        });
        let cloned = clone_on(&shared.workers, "lane-host", REPO);
        assert_eq!(cloned.as_ref(), Ok(&refused));
        assert_eq!(remove_on(&shared.workers, "lane-host", REPO), Ok(refused));
    }
}

#[test]
fn a_connected_host_is_sent_the_order_with_no_token_and_a_bad_name_is_not_sent() {
    let (_dir, addr, shared, _config) = issued_listener("clone-order", true);
    let (mut stream, mut reader, line) = link(&addr, TOKEN);
    assert!(line.contains("registered"), "{line}");
    held(&shared);
    for name in ["../widgets", "/example/widgets", "widgets"] {
        assert!(
            clone_on(&shared.workers, "lane-host", name).is_err(),
            "{name}"
        );
        assert!(
            remove_on(&shared.workers, "lane-host", name).is_err(),
            "{name}"
        );
    }
    let asking = shared.clone();
    let asked = std::thread::spawn(move || clone_on(&asking.workers, "lane-host", REPO));
    // The first line after `registered`: no refused name was sent.
    let order = reply(&mut reader, "the clone order");
    let Ok(Message::CloneRepo {
        id,
        repo,
        github_token,
    }) = serde_json::from_str(&order)
    else {
        panic!("{order}");
    };
    assert_eq!((repo.as_str(), github_token), (REPO, None));
    let done = Message::Reply {
        id,
        ok: serde_json::Value::Null,
    };
    stream.write_all(done.line().as_bytes()).unwrap();
    assert_eq!(asked.join().unwrap(), Ok(HostAnswer::Done));
}

#[test]
fn a_start_and_a_reload_order_no_clone() {
    let (dir, addr, shared, config) = issued_listener("clone-reload", true);
    drop((shared, config));
    let tcp = TcpListener::bind("127.0.0.1:0").unwrap();
    let listen = tcp.local_addr().unwrap().to_string();
    assert_ne!(listen, addr);
    let live = crate::config::Live::from(super::config(&dir, &listen, TOKEN));
    let listener = serving(live.clone(), Arc::new(Shared::new(1)));
    std::thread::spawn(move || listener.serve(tcp));
    // The host reports no repo, so it lacks every one `yardd` has.
    let (mut stream, mut reader, line) = link(&listen, TOKEN);
    assert!(line.contains("registered"), "{line}");
    for seq in 1..=2 {
        stream.write_all(beat(seq).as_bytes()).unwrap();
        let next = reply(&mut reader, "heartbeat_ack");
        assert!(next.contains("heartbeat_ack"), "{next}");
        live.replace(super::config(&dir, &listen, TOKEN), live.file());
    }
}
