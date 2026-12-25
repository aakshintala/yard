//! Role activation ticks do not wait for the confined service-host worker.

use super::*;
use crate::ports::job_runner::{JobRunner, fake::FakeJobRunner};
use std::sync::atomic::{AtomicUsize, Ordering};

struct LocalRoles(AtomicUsize);

impl Lanes for LocalRoles {
    fn pass(&self, ticket: TicketId, shared: &Shared) -> Result<Report, ConductorError> {
        Failing.pass(ticket, shared)
    }

    fn main_ci(&self, repo: &str) -> Result<BaseCi, ConductorError> {
        Failing.main_ci(repo)
    }

    fn adopt(
        &self,
        ticket: TicketId,
        from: &str,
        to: &str,
        changed: bool,
    ) -> Result<Vec<EventRow>, ConductorError> {
        Failing.adopt(ticket, from, to, changed)
    }

    fn activation_jobs(&self) -> Result<Box<dyn JobRunner>, PortError> {
        self.0.fetch_add(1, Ordering::SeqCst);
        Ok(Box::new(FakeJobRunner::new()))
    }
}

#[test]
fn activations_are_polled_with_the_confined_service_host_worker_disconnected() {
    let (mut config, dir) = config("local-roles-remote-lanes");
    let charter = dir.join("charter.md");
    std::fs::write(&charter, "# Role\n## May decide\n").unwrap();
    let role: crate::config::Role = toml::from_str(&format!(
        "charter = {charter:?}\nmodel = {{ model = \"model-a\", family = \"family-a\" }}\nmax_tokens_per_day = 1000000\nimprove_every_hours = 0\n"
    )).unwrap();
    config.roles = Some([("flywheel".to_string(), role)].into());
    let host = config.service.host.clone();
    config.hosts.get_mut(&host).unwrap().worker_token = Some(dir.join("worker.token"));
    let shared = Arc::new(Shared::new(1));
    assert!(!connected(&config, &shared, &host));
    let jobs = Arc::new(LocalRoles(AtomicUsize::new(0)));
    let clock = Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1000)));
    let mut dispatcher = Dispatcher::new(config, clock, jobs.clone(), shared).unwrap();
    let shared = dispatcher.shared.clone();
    let tick = shared.tick.begin(dispatcher.clock.clone());
    dispatcher.activate(&tick);
    assert_eq!(jobs.0.load(Ordering::SeqCst), 1);
}
