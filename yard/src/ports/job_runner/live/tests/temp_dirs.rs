//! A check run's temp dir: each run of a check has its own, under a short
//! name, and its end or stop removes that one alone (t-1442).

use super::*;

const KEY: &str = "t-1434-check-1797972435443-28113";

#[test]
fn every_run_of_a_check_has_its_own_short_temp_dir_name() {
    let root = Path::new("/check-tmp");
    let name = |key: &str| {
        let dir = temp_dir(root, key);
        dir.strip_prefix(root).unwrap().display().to_string()
    };
    assert_eq!(name(KEY), "28113");
    assert_eq!(name(&format!("{KEY}-rerun")), "28113r");
    assert_eq!(name(&format!("{KEY}-base")), "28113b");
    assert_eq!(name(&format!("{KEY}-test")), "28113t");
    assert_eq!(name(&format!("{KEY}-test-rerun")), "28113tr");
    assert_eq!(name(&format!("{KEY}-test-base")), "28113tb");
    // Another check of the same ticket, started in the same millisecond.
    assert_eq!(name("t-1434-check-1797972435443-28114"), "28114");
    // A key with no number still gets a short name of its own.
    let (one, two) = (name("t-1-check-one"), name("t-1-check-two"));
    assert!(one.len() <= 12 && two.len() <= 12, "{one} {two}");
    assert_ne!(one, two);
}

#[test]
fn ending_or_stopping_a_run_removes_its_own_temp_dir_and_no_other() {
    let setup = Setup::new("check-tmp-own");
    let mut config = setup.config();
    // Each run waits for the release file named like its temp dir.
    let root = setup.root.display();
    config.check = format!(
        "while [ ! -f {root}/release.${{TMPDIR##*/}} ] && [ -d {root} ]; do sleep 0.01; done"
    );
    let runner = LiveJobRunner::new(config);
    let tmp = setup.root.join("tmp");
    let keys = [
        KEY.to_string(),
        format!("{KEY}-rerun"),
        format!("{KEY}-base"),
    ];
    let jobs: Vec<_> = keys
        .iter()
        .map(|key| runner.start(key, &setup.spec(JobKind::Check)).unwrap())
        .collect();
    let dirs: Vec<_> = keys.iter().map(|key| temp_dir(&tmp, key)).collect();
    wait_until("each run to make its temp dir", || {
        dirs.iter().all(|dir| dir.is_dir())
    });
    let left = || dirs.iter().map(|dir| dir.is_dir()).collect::<Vec<_>>();

    // A rerun that ends by itself.
    fs::write(setup.root.join("release.28113r"), "").unwrap();
    assert_eq!(runner.wait(&jobs[1]).unwrap(), JobState::Succeeded);
    assert_eq!(left(), [true, false, true]);

    // A stopped base run, and the dir an older runner named by its key.
    let old = tmp.join(&keys[2]);
    fs::create_dir_all(&old).unwrap();
    runner.stop(&keys[2]).unwrap();
    assert_eq!(left(), [true, false, false]);
    assert!(!old.exists());

    runner.stop(&keys[0]).unwrap();
    assert_eq!(left(), [false, false, false]);
}
