//! A real job's token refuses merge approval and another ticket's write,
//! without preventing the job from writing to its own parked ticket.

use std::fs;
use std::time::Duration;

use serde_json::json;
use yard::ports::job_runner::JobKind;
use yard::types::TicketId;

use super::pass::{Held, Model, Pass};

fn park(pass: &Pass, ticket: TicketId) {
    pass.rig
        .yard
        .store()
        .append_event(
            ticket,
            "parked",
            &json!({
                "step": "build", "reason": "job_failed", "seen": "", "logs": []
            }),
        )
        .unwrap();
}

fn refused_then_own_write(name: &str, command: &str, reason: &str) {
    let mut pass = Pass::new(name, Held::Build, Model::default());
    pass.rig
        .yard
        .edit_config(|text| text.replace("enforce = \"off\"", "enforce = \"on\""));
    let root = pass.rig.yard.root.path();
    let model = root.join("claude");
    let script = fs::read_to_string(&model).unwrap();
    let extra = format!(
        r#"
  read own other < "$marks/tickets"
  "$yard" {command} > "$marks/refusal" 2>&1
  echo $? > "$marks/refusal-status"
  while [ ! -f "$marks/continue" ]; do sleep 0.05; done
  "$yard" unpark "$own" > "$marks/own" 2>&1
  echo $? > "$marks/own-status"
  while [ ! -f "$marks/finish" ]; do sleep 0.05; done
  "#
    );
    let needle = "echo built > widget.txt";
    assert_eq!(script.matches(needle).count(), 1);
    fs::write(
        &model,
        script.replace(needle, &format!("{extra}\n  {needle}")),
    )
    .unwrap();
    let other = pass.ticket();
    park(&pass, other);
    pass.start();
    let own = pass.ticket();
    pass.held(own, JobKind::Build);
    park(&pass, own);
    let marks = pass.go.parent().unwrap();
    fs::write(marks.join("tickets"), format!("{own} {other}\n")).unwrap();
    let before_own = serde_json::to_value(pass.events(own)).unwrap();
    let before_other = serde_json::to_value(pass.events(other)).unwrap();
    pass.open();
    assert!(
        pass.rig.yard.wait_for(
            Duration::from_secs(10),
            || marks.join("refusal-status").exists(),
            || {}
        ),
        "{}",
        pass.logs()
    );
    let output = fs::read_to_string(marks.join("refusal")).unwrap();
    assert_ne!(
        fs::read_to_string(marks.join("refusal-status"))
            .unwrap()
            .trim(),
        "0",
        "{output}"
    );
    assert!(output.contains(reason), "{output}");
    assert_eq!(serde_json::to_value(pass.events(own)).unwrap(), before_own);
    assert_eq!(
        serde_json::to_value(pass.events(other)).unwrap(),
        before_other
    );
    fs::write(marks.join("continue"), "").unwrap();
    assert!(
        pass.rig.yard.wait_for(
            Duration::from_secs(10),
            || marks.join("own-status").exists(),
            || {}
        ),
        "{}",
        pass.logs()
    );
    let own_output = fs::read_to_string(marks.join("own")).unwrap();
    assert_eq!(
        fs::read_to_string(marks.join("own-status")).unwrap().trim(),
        "0",
        "{own_output}"
    );
    assert_eq!(pass.count(own, "unparked"), 1, "{own_output}");
    assert_eq!(
        serde_json::to_value(pass.events(other)).unwrap(),
        before_other
    );
    fs::write(marks.join("finish"), "").unwrap();
}

#[test]
fn a_jobs_token_cannot_approve_a_merge_but_can_write_its_own_ticket() {
    refused_then_own_write(
        "refuse-approval",
        "approve \"$own\" --head 0123456789012345678901234567890123456789",
        "approve a head for merge",
    );
}

#[test]
fn a_jobs_token_cannot_write_another_ticket_but_can_write_its_own() {
    refused_then_own_write("refuse-other", "unpark \"$other\"", "unpark");
}
