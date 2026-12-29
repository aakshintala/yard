//! The pass kit served to the app's journey test (`app/src/live_tests/journey.rs`),
//! which shares no crate with yard and so runs this test as a program. The test
//! is ignored: by itself it waits on its stdin. Edit it for: what that journey
//! needs from yardd, the fake GitHub or the store.
//!
//! It writes lines that start `RIG `: first the console's origin, the owner's
//! session token and the ticket's id, once the question job is held at its
//! gate, with CI set to stay running. Each `go` line on stdin lets the job or
//! check then held go on. A `ci` line passes CI; it waits for the ticket to
//! settle and writes where it stands and what the store holds as its cost. It
//! ends, and stops every process it started, when stdin closes.

use std::io::BufRead;

use yard::ports::job_runner::JobKind;
use yard::service::actor::{self, Kind};
use yard::service::owner::sha256_hex;
use yard::types::Timestamp;

use super::pass::{Held, Model, Pass};

#[test]
#[ignore = "run by the app's journey test, which writes its stdin"]
fn serve_one_ticket_to_the_app() {
    let mut pass = Pass::new("app", Held::Each, Model::default());
    pass.rig.yard.console = "origin = \"http://localhost\"\nrp_id = \"localhost\"\n".into();
    pass.rig.yard.edit_config(|text| text);
    pass.code_host.state().ci_running = true;
    pass.start();

    // A session on an enrolled passkey: what signing in would leave.
    let store = pass.rig.yard.store();
    let expires = Timestamp(store.now().0 + 3_600_000);
    store
        .new_enrolment("app-code", "app test", expires, "owner")
        .unwrap();
    let credential = store
        .finish_enrolment("app-code", "app-credential", "{}", 0)
        .unwrap()
        .unwrap();
    let session = actor::generate(Kind::Role).unwrap();
    store
        .new_session(&sha256_hex(session.as_bytes()), credential.id, expires)
        .unwrap();

    let ticket = pass.ticket();
    pass.held(ticket, JobKind::Questions);
    // The newline ends the line libtest leaves open with the test's name.
    println!("\nRIG http://{} {session} {ticket}", pass.rig.yard.listen());

    let mut lines = std::io::stdin().lock().lines();
    loop {
        match lines.next().map(Result::unwrap).as_deref() {
            Some("go") => pass.open(),
            Some("ci") => break,
            _ => return,
        }
    }
    pass.code_host.state().ci_running = false;
    let standing = pass.settle(ticket);
    // Added here from the jobs' rows: not the sum the console serves.
    let jobs = pass.rig.jobs_of(ticket);
    let cost: f64 = jobs.iter().filter_map(|job| job.usage.cost_usd).sum();
    println!("\nRIG {standing} {cost:.2}");
    lines.for_each(drop);
}
