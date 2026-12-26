//! D-646-1: `yard slot run` waits for a slot no longer than its cap
//! (`--max-wait`, else `CARGO_SLOT_MAX_WAIT`, else 540 s). Past it, it gives
//! up its place in the queue, says to run it again and exits 75, so a
//! harness's tool timeout never kills a build that only waited.

use super::*;

#[test]
fn a_slot_run_past_its_cap_with_the_slot_held_exits_75_and_says_run_it_again() {
    let world = World::with("slot-max-wait", |text| {
        text.replacen(
            "base_branch = \"main\"\n",
            "base_branch = \"main\"\njob_build_dir = \"worktree\"\n",
            1,
        )
    });
    let a = world.ticket("a", TicketKind::Task);
    let job = world.running_build(a);
    let holder = "run@lane-host";
    world
        .store
        .claim(a, holder, Duration::from_secs(3600))
        .unwrap();
    let token = claimed_lane_token(&world, a, holder, "yard_lane_slot_max_wait");
    let host = world.config().service.host.clone();
    let slots = world.shared.slots(&host);
    slots.free_key(&job);
    slots.set_cap(1);
    // Another build holds the host's one slot throughout.
    slots
        .take("other.slot.1-1", Duration::ZERO, &Default::default())
        .unwrap();
    let listener = yard::service::console::bind("127.0.0.1:0".parse().unwrap()).unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let console = yard::service::console::Console {
        config: world.config().clone().into(),
        clock: world.clock.clone(),
        shared: world.shared.clone(),
        lanes: world.lanes.clone(),
        timeout: Duration::from_secs(120),
    };
    std::thread::spawn(move || console.serve(listener));
    let lane = world
        .config()
        .worktrees
        .join("example/widgets")
        .join(a.to_string());
    std::fs::create_dir_all(&lane).unwrap();
    let ran = world.dir.join("ran");
    // Where the job records its slot waits, which its timeout leaves out.
    let waits = world.dir.join("slot-waits");
    let waited = || yard::ports::job_runner::slot_waits::total(&waits);
    let slot_run = |cap: &[&str], env: Option<&str>| {
        let mut command = hermetic::command(env!("CARGO_BIN_EXE_yard"));
        command
            .env("YARD_SLOT_WAITS", &waits)
            .current_dir(&lane)
            .env("YARD_URL", &url)
            .env("YARD_TOKEN", &token)
            .env("YARD_JOB", &job)
            .args(["slot", "run"])
            .args(cap)
            .args(["--", "touch"])
            .arg(&ran)
            .stdin(std::process::Stdio::null());
        if let Some(secs) = env {
            command.env("CARGO_SLOT_MAX_WAIT", secs);
        }
        let started = std::time::Instant::now();
        let output = command.output().unwrap();
        (output, started.elapsed())
    };

    let (output, took) = slot_run(&["--max-wait", "2"], None);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(75), "{stderr}");
    assert!(
        stderr.contains("no build slot within 2 s; run it again"),
        "{stderr}"
    );
    assert!(took < Duration::from_secs(20), "it waited {took:?}");
    assert!(!ran.exists(), "the command ran with no slot");
    // The wait that ended with 75 is recorded, and over.
    let gave_up = waited();
    assert!(gave_up >= Duration::from_millis(1500), "{gave_up:?}");
    std::thread::sleep(Duration::from_millis(50));
    assert_eq!(waited(), gave_up);
    // Its place in the queue is given up, and the holder keeps the slot.
    // A take the caller stopped waiting on at the cap ends on yardd's side
    // within its own bound, so it is waited for, not read at once.
    let until = std::time::Instant::now() + Duration::from_secs(10);
    while slots.queued() > 0 && std::time::Instant::now() < until {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(slots.queued(), 0);
    assert_eq!(
        slots.numbers().get(&1).map(String::as_str),
        Some("other.slot.1-1")
    );

    // The environment variable sets the cap when the flag does not.
    let (output, _) = slot_run(&[], Some("1"));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(75), "{stderr}");
    assert!(
        stderr.contains("no build slot within 1 s; run it again"),
        "{stderr}"
    );

    // A negative or non-integer cap is refused before any wait.
    for bad in ["-1", "1.5"] {
        let (output, _) = slot_run(&["--max-wait", bad], None);
        assert_eq!(output.status.code(), Some(2), "{bad}");
        let (output, _) = slot_run(&[], Some(bad));
        assert_eq!(output.status.code(), Some(2), "{bad}");
    }
    assert!(!ran.exists());

    // A wait that ends in a slot is recorded up to the command's start, its
    // run left out, and the command is not given the record to write to.
    // The guard runs a command only in the lane's worktree.
    let init = hermetic::command("git")
        .args(["init", "-q"])
        .current_dir(&lane)
        .status()
        .unwrap();
    assert!(init.success());
    let before = waited();
    let (output, took) = std::thread::scope(|scope| {
        scope.spawn(|| {
            std::thread::sleep(Duration::from_secs(2));
            slots.free_key("other.slot.1-1");
        });
        let mut command = hermetic::command(env!("CARGO_BIN_EXE_yard"));
        command
            .current_dir(&lane)
            .env("YARD_SLOT_WAITS", &waits)
            .env("YARD_URL", &url)
            .env("YARD_TOKEN", &token)
            .env("YARD_JOB", &job)
            .args(["slot", "run", "--max-wait", "60", "--", "sh", "-c"])
            .arg("test -z \"$YARD_SLOT_WAITS\" && sleep 4")
            .stdin(std::process::Stdio::null());
        let started = std::time::Instant::now();
        let output = command.output().unwrap();
        (output, started.elapsed())
    });
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(0), "{stderr}");
    let wait = waited() - before;
    assert!(wait >= Duration::from_millis(1500), "{wait:?}");
    assert!(
        wait + Duration::from_millis(3500) <= took,
        "{wait:?} of {took:?}"
    );
}

/// A proxy in front of `yardd`: it answers the first take and the first claim
/// with its own 502 page, as while `yardd` restarts, and passes every other
/// request on. Its URL, and the requests it refused, in order.
fn proxy_with_outages(yardd: std::net::SocketAddr) -> (String, Arc<Mutex<Vec<&'static str>>>) {
    use std::io::{BufRead, BufReader, Read, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let refused = Arc::new(Mutex::new(Vec::new()));
    let seen = refused.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut caller = BufReader::new(stream.unwrap());
            let (mut head, mut length) = (String::new(), 0);
            loop {
                let mut line = String::new();
                if caller.read_line(&mut line).unwrap() == 0 || line == "\r\n" {
                    break;
                }
                let lower = line.to_ascii_lowercase();
                if let Some(value) = lower.strip_prefix("content-length:") {
                    length = value.trim().parse().unwrap();
                }
                // One request a connection, so each is seen here.
                if !lower.starts_with("connection:") {
                    head.push_str(&line);
                }
            }
            let mut body = vec![0; length];
            caller.read_exact(&mut body).unwrap();
            let text = String::from_utf8_lossy(&body).to_ascii_lowercase();
            let kind = ["take", "claim"]
                .into_iter()
                .find(|kind| text.contains(&format!("\"{kind}\"")));
            let mut caller = caller.into_inner();
            if let Some(kind) = kind
                && !seen.lock().unwrap().contains(&kind)
            {
                seen.lock().unwrap().push(kind);
                let page = "<html>502 Bad Gateway</html>";
                let answer = format!(
                    "HTTP/1.1 502 Bad Gateway\r\nContent-Length: {}\r\n\
                     Connection: close\r\n\r\n{page}",
                    page.len()
                );
                caller.write_all(answer.as_bytes()).unwrap();
                continue;
            }
            std::thread::spawn(move || {
                let mut yardd = std::net::TcpStream::connect(yardd).unwrap();
                let head = format!("{head}Connection: close\r\n\r\n");
                yardd.write_all(head.as_bytes()).unwrap();
                yardd.write_all(&body).unwrap();
                let _ = std::io::copy(&mut yardd, &mut caller);
            });
        }
    });
    (url, refused)
}

/// t-1350: a `yardd` out of reach at the take, and again at the guard's
/// claim, is asked again; once it is back it grants the slot, the command
/// runs, and the slot is freed.
#[test]
fn a_slot_run_that_outlives_an_outage_takes_its_slot_and_runs_the_command() {
    let world = World::with("slot-outage", |text| {
        text.replacen(
            "base_branch = \"main\"\n",
            "base_branch = \"main\"\njob_build_dir = \"worktree\"\n",
            1,
        )
    });
    let a = world.ticket("a", TicketKind::Task);
    let job = world.running_build(a);
    let holder = "run@lane-host";
    world
        .store
        .claim(a, holder, Duration::from_secs(3600))
        .unwrap();
    let token = claimed_lane_token(&world, a, holder, "yard_lane_slot_outage");
    let host = world.config().service.host.clone();
    let slots = world.shared.slots(&host);
    slots.free_key(&job);
    slots.set_cap(1);
    let listener = yard::service::console::bind("127.0.0.1:0".parse().unwrap()).unwrap();
    let (url, refused) = proxy_with_outages(listener.local_addr().unwrap());
    let console = yard::service::console::Console {
        config: world.config().clone().into(),
        clock: world.clock.clone(),
        shared: world.shared.clone(),
        lanes: world.lanes.clone(),
        timeout: Duration::from_secs(120),
    };
    std::thread::spawn(move || console.serve(listener));
    let worktrees = world.config().worktrees.clone();
    let lane = worktrees.join("example/widgets").join(a.to_string());
    std::fs::create_dir_all(&lane).unwrap();
    let init = hermetic::command("git")
        .args(["init", "-q"])
        .current_dir(&lane)
        .status()
        .unwrap();
    assert!(init.success());

    let ran = world.dir.join("ran");
    let freer_file = world.dir.join("outage-freer.pid");
    let child = hermetic::command(env!("CARGO_BIN_EXE_yard"))
        .env("YARD_TEST_FREER_PID", &freer_file)
        .current_dir(&lane)
        .env("YARD_URL", &url)
        .env("YARD_TOKEN", &token)
        .env("YARD_JOB", &job)
        .args(["slot", "run", "--max-wait", "60", "--", "touch"])
        .arg(&ran)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let mut child =
        freer_support::GuardedChild::new(child, freer_file, worktrees.join(".guards"), &job);
    let status = child.wait().unwrap();
    assert_eq!(status.code(), Some(0));
    assert_eq!(*refused.lock().unwrap(), ["take", "claim"]);
    assert!(ran.exists(), "the command did not run");
    wait_until("the slot is freed", || slots.numbers().is_empty());
}
