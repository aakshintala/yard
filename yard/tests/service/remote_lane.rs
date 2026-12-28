use super::*;

use std::io::{BufReader, Write};

use yard::ports::job_runner::remote::{Connection, RemoteJobRunner, no_lane_token};
use yard::worker::protocol::{Ended, Message};

/// A world whose one host, `lane-host`, runs its jobs through a worker, as
/// a lane host with a `worker_token` does. Connect the worker with
/// [`World::connect_remote_lane`] before a tick: until then the host is down.
pub(super) fn remote_lane_world(name: &str) -> World {
    let briefs = concat!(env!("CARGO_MANIFEST_DIR"), "/briefs");
    World::with(name, |text| {
        text.replacen(
            "builds = 1\n",
            "builds = 1\nworker_token = \"keys/lane.token\"\n",
            1,
        )
        .replacen(
            "[service]\n",
            "[service]\nworker_listen = \"127.0.0.1:7979\"\n",
            1,
        )
        .replacen(
            "briefs = \"briefs\"\n",
            &format!("briefs = {briefs:?}\n"),
            1,
        )
    })
}

/// A fake `yard worker` for `lane-host`, connected to yardd over a real
/// socket: it answers each `launch` with `started`, keeps the job's key,
/// and ends the job at once as failed, so the pass that launched it goes on.
pub(super) struct RemoteLane {
    launched: Arc<Mutex<Vec<String>>>,
}

impl RemoteLane {
    /// The keys of the jobs yardd launched on this worker, oldest first.
    pub(super) fn launched(&self) -> Vec<String> {
        self.launched.lock().unwrap().clone()
    }
}

/// What the fake worker says of each job it ran.
fn failed() -> Ended {
    Ended {
        manifest: None,
        state: JobState::Failed,
        exit: "exit 1".to_string(),
        log: "text".to_string(),
        tokens: Some(37),
        usage: Usage::default(),
        output: JobOutput::Plan {
            plan: "the worker kept this result".to_string(),
        },
        cut: false,
        files: Vec::new(),
    }
}

/// The fake worker's answer to one line from yardd: the lines it writes
/// back, in order.
fn answer(message: Message, launched: &Mutex<Vec<String>>) -> Vec<Message> {
    match message {
        Message::Launch { id, key, .. } => {
            launched.lock().unwrap().push(key.clone());
            let started = Message::Started {
                id,
                key: key.clone(),
                handle: key.clone(),
                tools: None,
                nonce: None,
                head: None,
            };
            let finished = Message::Finished {
                key,
                ended: failed(),
            };
            vec![started, finished]
        }
        Message::Send { id, .. } => vec![Message::Reply {
            id,
            ok: serde_json::json!("ended"),
        }],
        Message::Tokens { id, .. } => vec![Message::Reply {
            id,
            ok: serde_json::json!(37),
        }],
        Message::Result { id, .. } => vec![Message::Reply {
            id,
            ok: serde_json::to_value(failed()).unwrap(),
        }],
        // No job yet under the key, no tokens, and anything else asked is
        // done: a cancel, a fetch of a log it does not keep.
        message => match message.id() {
            Some(id) => vec![Message::Reply {
                id,
                ok: serde_json::Value::Null,
            }],
            None => Vec::new(),
        },
    }
}

impl World {
    /// Connect a fake worker for `lane-host` that has sent its `capacity`,
    /// listing every repo of the config, and run every pass's jobs through
    /// it: a [`RemoteJobRunner`] over that connection, with yardd's own
    /// policy picking the model and filling the brief.
    pub(super) fn connect_remote_lane(&self) -> RemoteLane {
        self.connect_remote_lane_with(answer)
    }

    fn connect_remote_lane_with(
        &self,
        answer: impl Fn(Message, &Mutex<Vec<String>>) -> Vec<Message> + Send + 'static,
    ) -> RemoteLane {
        let host = "lane-host";
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let yardd = std::net::TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (worker, _) = listener.accept().unwrap();
        let connection = Arc::new(Connection::new(host, yardd.try_clone().unwrap()));
        connection.receive(Message::Capacity {
            lanes: None,
            builds: None,
            jobs: None,
            repos: self.config().repos.keys().cloned().collect(),
            only_marked: false,
            refuse_harness: Vec::new(),
            check_env: Vec::new(),
            test_threads: None,
            os: None,
            split: false,
        });
        // What the worker writes reaches yardd's side of the connection.
        let receiving = connection.clone();
        std::thread::spawn(move || {
            let mut reader = BufReader::new(yardd);
            while let Ok(Some(message)) = yard::worker::read(&mut reader) {
                receiving.receive(message);
            }
        });
        let launched = Arc::new(Mutex::new(Vec::new()));
        let kept = launched.clone();
        let mut replies = worker.try_clone().unwrap();
        std::thread::spawn(move || {
            let mut reader = BufReader::new(worker);
            while let Ok(Some(message)) = yard::worker::read(&mut reader) {
                for line in answer(message, &kept) {
                    if replies.write_all(line.line().as_bytes()).is_err() {
                        return;
                    }
                }
            }
        });
        assert!(self.shared.workers.insert(connection));
        let tokens = yard::ports::github::live::TokenCache::default();
        let policy = yard::cli::live_ports(self.config(), Path::new("yard"), None, &tokens)
            .unwrap()
            .jobs;
        *self.lanes.remote.lock().unwrap() = Some(RemoteJobRunner {
            workers: self.shared.workers.clone(),
            host: host.to_string(),
            lane_token: no_lane_token(),
            policy,
            review: None,
            order_review: None,
            send_mid_run: true,
        });
        RemoteLane { launched }
    }
}

/// Finished results must not consume the daemon's memory without bound.
#[cfg(target_os = "linux")]
#[test]
fn finished_results_do_not_accumulate_without_bound() {
    fn anonymous_kb() -> u64 {
        std::fs::read_to_string("/proc/self/status")
            .unwrap()
            .lines()
            .find_map(|line| line.strip_prefix("RssAnon:"))
            .unwrap()
            .split_whitespace()
            .next()
            .unwrap()
            .parse()
            .unwrap()
    }
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let _worker = std::net::TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    let connection = Connection::new("lane-host", listener.accept().unwrap().0);
    let before = anonymous_kb();
    for index in 0..8192 {
        let mut ended = failed();
        ended.output = JobOutput::Review {
            findings: vec![("finding ".repeat(2048), Cause::Implementation)],
            blocks_main: Vec::new(),
            notes: Vec::new(),
        };
        connection.receive(Message::Finished {
            key: format!("job-{index}"),
            ended,
        });
    }
    let growth = anonymous_kb().saturating_sub(before);
    eprintln!(
        "finished result retention: growth={growth} KiB, now={} KiB",
        anonymous_kb()
    );
    if let Some(own) = yard::memory::own() {
        eprintln!(
            "finished result retention: peak={} KiB",
            own.peak_bytes / 1024
        );
    }
    // 64 MiB is less than half the daemon's 150 MiB own-memory limit,
    // leaving room for the store and live requests. It is a regression
    // ceiling, not a measurement of the live service's allocation budget.
    assert!(growth < 64 * 1024, "finished results added {growth} KiB");
}

/// Eviction must not turn a completed job into running or lose its result.
#[test]
fn evicted_finished_results_are_read_from_the_worker() {
    let world = remote_lane_world("evicted-results");
    let _lane = world.connect_remote_lane();
    let connection = world.shared.workers.get("lane-host").unwrap();
    for index in 0..8192 {
        connection.receive(Message::Finished {
            key: format!("job-{index}"),
            ended: failed(),
        });
    }
    let runners = world.lanes.remote.lock().unwrap();
    let runner = runners.as_ref().unwrap();
    let job = yard::ports::job_runner::JobHandle("job-0".to_string());
    assert_eq!(
        runner.wait_for(&job, Duration::ZERO).unwrap(),
        Some(JobState::Failed)
    );
    assert_eq!(runner.send(&job, "hello").unwrap(), harness::Sent::Ended);
    assert_eq!(runner.reported_tokens(&job).unwrap(), Some(37));
    let result = runner.result(&job).unwrap();
    assert_eq!(result.tokens, Some(37));
    assert_eq!(
        result.output,
        JobOutput::Plan {
            plan: "the worker kept this result".to_string(),
        }
    );
    connection.close();
}

/// Even a notification too large to keep must wake a waiter and let the
/// worker supply the completed state, rather than waiting out the timeout.
#[test]
fn waiting_for_an_uncached_completion_asks_the_worker() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let world = remote_lane_world("uncached-wait");
    let queries = AtomicUsize::new(0);
    let _lane = world.connect_remote_lane_with(move |message, launched| {
        if let Message::Result { id, key } = message {
            let query = queries.fetch_add(1, Ordering::Relaxed);
            let mut replies = vec![Message::Reply {
                id,
                ok: if query == 0 {
                    serde_json::Value::Null
                } else {
                    serde_json::to_value(failed()).unwrap()
                },
            }];
            if query == 0 {
                replies.push(Message::Finished {
                    key,
                    ended: failed(),
                });
            }
            replies
        } else {
            answer(message, launched)
        }
    });
    let job = yard::ports::job_runner::JobHandle("uncached-".to_string() + &"x".repeat(8192));
    let runners = world.lanes.remote.lock().unwrap();
    let runner = runners.as_ref().unwrap();
    assert_eq!(
        runner.wait_for(&job, Duration::from_secs(5)).unwrap(),
        Some(JobState::Failed)
    );
    world.shared.workers.get("lane-host").unwrap().close();
}

/// A disconnect during the eviction fallback must leave a job waiting for
/// reconnection, not fail it as though its work had failed.
#[test]
fn disconnect_during_completion_lookup_keeps_waiting() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let world = remote_lane_world("completion-disconnect");
    let link: Arc<Mutex<Option<Arc<Connection>>>> = Arc::new(Mutex::new(None));
    let closing = link.clone();
    let queries = AtomicUsize::new(0);
    let _lane = world.connect_remote_lane_with(move |message, launched| {
        if let Message::Result { id, .. } = message {
            if queries.fetch_add(1, Ordering::Relaxed) == 0 {
                vec![
                    Message::Reply {
                        id,
                        ok: serde_json::Value::Null,
                    },
                    Message::Finished {
                        key: "another-job".into(),
                        ended: failed(),
                    },
                ]
            } else {
                closing.lock().unwrap().as_ref().unwrap().close();
                Vec::new()
            }
        } else {
            answer(message, launched)
        }
    });
    *link.lock().unwrap() = world.shared.workers.get("lane-host");
    let runners = world.lanes.remote.lock().unwrap();
    let runner = runners.as_ref().unwrap();
    let job = yard::ports::job_runner::JobHandle("still-running".into());
    assert_eq!(runner.wait_for(&job, Duration::from_secs(5)).unwrap(), None);
}

/// The harness itself: a claimed ticket's first model job goes to the
/// remote lane worker, through yardd's own policy and the worker protocol.
#[test]
fn a_pass_launches_a_model_job_through_the_remote_lane_worker() {
    let mut world = remote_lane_world("remote-lane");
    world.pending_ci();
    let a = world.ticket("a", TicketKind::Task);
    let lane = world.connect_remote_lane();
    assert_eq!(world.tick(), [a]);
    let launched = lane.launched();
    assert!(
        launched
            .first()
            .is_some_and(|key| key.starts_with(&format!("{a}-"))),
        "{launched:?}"
    );
    // The fake runner was never asked.
    assert!(world.lanes.jobs.lock().unwrap().started().is_empty());
}
