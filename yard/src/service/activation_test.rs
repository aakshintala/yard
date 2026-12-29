//! Shared activation-engine setup for service transport tests.

use std::path::Path;

/// A file-backed role with the same brief inputs as the activation tests.
pub(super) fn activation_config(dir: &Path, database: &Path) -> crate::config::Config {
    let charter = dir.join("restart-charter.md");
    std::fs::write(
        &charter,
        format!(
            "# Flywheel\n\nLand tickets.\n{}",
            crate::config::testing::MAY_DECIDE
        ),
    )
    .unwrap();
    let briefs = Path::new(env!("CARGO_MANIFEST_DIR")).join("briefs");
    let text = crate::config::testing::full("yard.db").replacen(
        "briefs = \"briefs\"",
        &format!("briefs = {:?}", briefs.display().to_string()),
        1,
    ) + &crate::config::testing::authority(dir)
        + "standup_chair = \"flywheel\"\n"
        + &format!(
            "\n[roles.flywheel]\ncharter = {:?}\nmodel = {{ model = \"model-a\", effort = \"medium\", family = \"family-a\" }}\nmax_tokens_per_day = 100000000\nimprove_every_hours = 0\n",
            charter.display().to_string()
        );
    let text = crate::config::testing::team_alerts(&text);
    let mut config = crate::config::testing::parse(&text, dir).unwrap();
    config.database = database.to_path_buf();
    config.status.every_hours = 0;
    config.jobs.state = dir.join("jobs");
    config
}
