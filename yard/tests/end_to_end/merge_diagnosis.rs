//! Merge repairs before and after the build of a diagnosed bug.

use super::*;
use yard::ports::job_runner::Diagnosis;

fn diagnosis(world: &World, ticket: TicketId) {
    world.append(
        ticket,
        &Event::Diagnosed {
            job: JobId(999),
            report: String::new(),
            verdict: Some(Diagnosis::Confirmed {
                file: "src/widget.rs".into(),
                line: 12,
                test: Some("widgets::holds_three".into()),
                command: None,
                local: true,
                ci_job: None,
                host: None,
                written: true,
                test_patch: Some("diagnosis test patch".into()),
            }),
            host_refused: None,
            node: None,
        },
    );
}

#[test]
fn repair_job_only_forgives_the_diagnosis_test_before_its_build() {
    for diagnosed in [false, true] {
        let world = World::new();
        let ticket = world.ticket(TicketKind::Task, &[]);
        if diagnosed {
            diagnosis(&world, ticket);
        }
        world.git.set_merge_main_after(
            1,
            MergeMain::Conflict {
                main: sha("main1"),
                paths: vec!["src/widget.rs".into()],
            },
        );
        world.code_host.open_with(CheckState::Pending);
        world.run(ticket);
        let repairs = jobs_of(&world, JobKind::Fix);
        let brief = &repairs
            .iter()
            .find(|job| job.conflict.is_some())
            .expect("pre-build repair")
            .brief;
        assert_eq!(
            brief.contains("`widgets::holds_three`"),
            diagnosed,
            "{brief}"
        );
        if diagnosed {
            assert!(brief.contains("expected to fail until the build fixes the bug"));
            assert!(brief.contains("naming this test in `traps`"));
            assert!(brief.contains("Any other failure still requires `blocked`"));
        }
    }

    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    diagnosis(&world, ticket);
    world.code_host.open_with(CheckState::Pending);
    world.run(ticket);
    assert!(world.record(ticket).iter().any(|name| name == "build.done"));
    place_at(&world, ticket, "build", "Build again after the fix");
    conflict_in_widget(&world);
    world.run(ticket);
    let repairs = jobs_of(&world, JobKind::Fix);
    let brief = &repairs
        .iter()
        .find(|job| job.conflict.is_some())
        .expect("repair after placement")
        .brief;
    assert!(
        !brief.contains("Expected diagnosis test failure"),
        "{brief}"
    );
}
