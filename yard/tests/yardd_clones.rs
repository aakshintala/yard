//! The real `yardd` binary orders no clone of a connected host that lacks a
//! configured one, at its start or at a `yard config reload` (t-3131).

use crate::hermetic;

use std::io::{BufRead, BufReader, ErrorKind, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::process::{Child, Stdio};
use std::time::{Duration, Instant};

use yard::worker::protocol::{BUILD, Message, VERSION};

/// The daemon, killed when the test ends.
struct Daemon(Child);

impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// The host's end of the link, keeping every line `yardd` sends.
struct Host {
    stream: TcpStream,
    reader: BufReader<TcpStream>,
    line: String,
    seen: Vec<String>,
    seq: u64,
}

impl Host {
    fn send(&mut self, message: Message) {
        self.stream.write_all(message.line().as_bytes()).unwrap();
    }

    /// Beat and read for `span`: long enough for several passes.
    fn listen(&mut self, span: Duration) {
        let until = Instant::now() + span;
        let acks = |seen: &[String]| seen.iter().filter(|l| l.contains("heartbeat_ack")).count();
        let before = acks(&self.seen);
        while Instant::now() < until {
            self.seq += 1;
            self.send(Message::Heartbeat {
                seq: self.seq,
                running: 0,
                gauges: None,
                guards: None,
            });
            let next = Instant::now() + Duration::from_millis(200);
            while Instant::now() < next {
                match self.reader.read_line(&mut self.line) {
                    Ok(0) => panic!("yardd closed the connection: {:?}", self.seen),
                    Ok(_) => self.seen.push(std::mem::take(&mut self.line)),
                    Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {}
                    Err(e) => panic!("{e}"),
                }
            }
        }
        assert!(acks(&self.seen) > before, "{:?}", self.seen);
    }
}

#[test]
fn a_start_and_a_reload_of_yardd_order_no_clone() {
    let dir = PathBuf::from("/tmp").join(format!("yardd-clones-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    for sub in ["clones", "worktrees", "jobs", "tmp", "backups", "keys"] {
        std::fs::create_dir_all(dir.join(sub)).unwrap();
    }
    const TOKEN: &str = "clones-fixture-worker-token-0000000000";
    std::fs::write(dir.join("keys/lane-host.token"), TOKEN).unwrap();
    let listen = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .to_string();
    let briefs = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("briefs");
    let text = include_str!("../yard.example.toml")
        .replace("tick_secs = 30", "tick_secs = 1")
        .replace(
            "worker_listen = \"100.64.0.1:7879\"",
            &format!("worker_listen = {listen:?}"),
        )
        .replace(
            "briefs = \"briefs\"",
            &format!("briefs = {:?}", briefs.display().to_string()),
        );
    let config = dir.join("yard.toml");
    std::fs::write(&config, &text).unwrap();

    let log = std::fs::File::create(dir.join("yardd.log")).unwrap();
    let _daemon = Daemon(
        hermetic::command(env!("CARGO_BIN_EXE_yardd"))
            .arg("--config")
            .arg(&config)
            .stdout(Stdio::null())
            .stderr(log)
            .spawn()
            .unwrap(),
    );
    let deadline = Instant::now() + Duration::from_secs(60);
    let stream = loop {
        match TcpStream::connect(&listen) {
            Ok(stream) => break stream,
            Err(error) => {
                let log = std::fs::read_to_string(dir.join("yardd.log")).unwrap();
                assert!(Instant::now() < deadline, "{error}: {log}");
                std::thread::sleep(Duration::from_millis(100));
            }
        }
    };
    stream
        .set_read_timeout(Some(Duration::from_millis(100)))
        .unwrap();
    let reader = BufReader::new(stream.try_clone().unwrap());
    let mut host = Host {
        stream,
        reader,
        line: String::new(),
        seen: Vec::new(),
        seq: 0,
    };
    host.send(Message::Register {
        host: "lane-host".to_string(),
        token: TOKEN.to_string(),
        version: VERSION.to_string(),
        build: BUILD.to_string(),
        clones: "clones".into(),
        worktrees: "worktrees".into(),
        guards: Some(Vec::new()),
        update: None,
        jobs: Vec::new(),
        pinned: false,
        tools: None,
        scope: Default::default(),
    });
    // The host reports no repo, so it lacks every configured one.
    host.listen(Duration::from_secs(3));
    assert!(host.seen[0].contains("registered"), "{:?}", host.seen);

    let changed = text.replace("tick_secs = 1", "tick_secs = 2");
    assert_ne!(changed, text);
    std::fs::write(&config, changed).unwrap();
    let reload = hermetic::command(env!("CARGO_BIN_EXE_yard"))
        .arg("--config")
        .arg(&config)
        .args(["config", "reload"])
        .stdin(Stdio::null())
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&reload.stdout);
    assert!(
        reload.status.success() && said.contains("tick_secs"),
        "{said}{}",
        String::from_utf8_lossy(&reload.stderr)
    );
    host.listen(Duration::from_secs(5));

    let ordered: Vec<&String> = host
        .seen
        .iter()
        .filter(|l| l.contains("clone_repo"))
        .collect();
    assert!(ordered.is_empty(), "{ordered:?}");
    // Nor did `yardd` make one of its own.
    let made: Vec<_> = std::fs::read_dir(dir.join("clones"))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.is_dir())
        .collect();
    assert!(made.is_empty(), "{made:?}");
    let _ = std::fs::remove_dir_all(&dir);
}
