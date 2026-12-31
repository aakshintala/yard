//! What a brief says of a job's skills.

use super::setup::Setup;
use super::*;
use crate::ports::job_runner::SkillText;
use crate::values::pipeline::SkillUse;

fn prompt(setup: &Setup, spec: &JobSpec) -> String {
    let runner = LiveJobRunner::new(setup.config());
    runner.prepare(spec).unwrap().prompt.unwrap()
}

/// The skills go in ahead of the job's own parts, under the line that ranks
/// the repo's documents, the ticket and the brief over them.
#[test]
fn a_brief_holds_its_skills_ahead_of_the_ticket_and_is_unchanged_without() {
    let setup = Setup::new("skills");
    let mut spec = setup.spec(JobKind::Build);
    let plain = prompt(&setup, &spec);
    assert!(!plain.contains("## Skills"), "{plain}");

    let skill = |name: &str, how, text: &str| (name.to_string(), how, text.to_string());
    spec.lane.skills = SkillText {
        skills: vec![
            skill("design", SkillUse::Useful, "Shape a module."),
            skill("tdd", SkillUse::Always, "Write the test first."),
        ],
        held: false,
    };
    let with = prompt(&setup, &spec);

    let section =
        "## Skills\n\nThis repo's documents, the ticket and this brief win over a skill.\n";
    let at = |part: &str| with.find(part).unwrap_or_else(|| panic!("{part}: {with}"));
    assert!(
        at(section) < at("- `yard skill show design`: Shape a module.")
            && at("- `yard skill show design`") < at("### Skill: tdd\n\nWrite the test first.")
            && at("Write the test first.") < at(&spec.brief),
        "{with}"
    );
    let start = at(section);
    let end = at("Write the test first.\n\n") + "Write the test first.\n\n".len();
    assert_eq!(format!("{}{}", &with[..start], &with[end..]), plain);
}
