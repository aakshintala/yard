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
    let slot_run = |cap: &[&str], env: Option<&str>| {
        let mut command = hermetic::command(env!("CARGO_BIN_EXE_yard"));
        command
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
}
