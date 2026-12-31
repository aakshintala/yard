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

#[test]
fn a_node_naming_a_skill_needs_the_skills_repo() {
    let node = "\n[pipeline.default.build]\nskills = { tdd = \"always\" }\n";
    let parse = |extra: &str| {
        let text = testing::full("yard.db") + node + extra;
        Config::parse(&text, Path::new("config"))
    };
    let error = parse("").unwrap_err().to_string();
    assert!(
        error.contains("pipeline.default.build.skills is set and there is no [skills] repo"),
        "{error}"
    );
    parse("\n[skills]\nrepo = \"example/skills\"\n").unwrap();

    let empty = testing::full("yard.db") + "\n[pipeline.default.build]\nskills = {}\n";
    let error = Config::parse(&empty, Path::new("config")).unwrap_err();
    assert!(
        error
            .to_string()
            .contains("pipeline.default.build.skills is set"),
        "{error}"
    );
}
