//! Tests of `[skills]`.

use super::*;

#[test]
fn skills_names_one_repo_that_need_not_be_served() {
    let parse = |extra: &str| {
        let text = testing::full("yard.db") + extra;
        Config::parse(&text, Path::new("config"))
    };
    assert_eq!(parse("").unwrap().skills, None);
    let config = parse("\n[skills]\nrepo = \"example/skills.pack\"\n").unwrap();
    assert_eq!(config.skills.unwrap().repo, "example/skills.pack");
    for bad in [
        "skills",
        "example/",
        "example/a/b",
        "../skills",
        "example/a b",
    ] {
        let error = parse(&format!("\n[skills]\nrepo = {bad:?}\n")).unwrap_err();
        assert!(
            error.to_string().contains("[skills] repo is"),
            "{bad}: {error}"
        );
    }
}
