//! The owner's read of the skills pack index.

use super::passkey::{enrolled, enrolled_in, request, sign};
use super::writes::post_json;
use super::*;

/// Gives `config` a collection of one skill, `method`, in a repository read
/// as yardd keeps it.
pub(super) fn keep_pack(config: &mut crate::config::Config) {
    config.skills = Some(crate::config::Skills {
        repo: "example/pack".into(),
    });
    let dir = config.jobs.state.join("skills/example/pack");
    let bare = dir.join("pack.git");
    std::fs::create_dir_all(&bare).unwrap();
    let git = |args: &[&str]| {
        let output = crate::testing::command(crate::testing::git())
            .arg("-C")
            .arg(&bare)
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success(), "git {args:?}");
        String::from_utf8(output.stdout).unwrap().trim().to_string()
    };
    git(&["init", "-q", "--bare"]);
    let text = dir.join("text");
    std::fs::write(
        &text,
        "---\nname: method\ndescription: A method\n---\n\n# Method\n\nFirst, look.\n",
    )
    .unwrap();
    let blob = git(&["hash-object", "-w", text.to_str().unwrap()]);
    let file = json!({"path": "SKILL.md", "mode": "100644", "size": 64, "blob": blob});
    let skill = json!({"name": "method", "description": "A method", "size": 64, "files": [file]});
    std::fs::write(
        dir.join("pack.json"),
        json!({
            "index": {"version": "abc123", "skills": [skill], "problems": []},
            "read_at": 1234,
            "failing": null
        })
        .to_string(),
    )
    .unwrap();
}

#[test]
fn a_skills_text_reads_without_its_front_matter_and_an_unknown_one_is_not_found() {
    let world = world("skill-text", Duration::from_secs(5));
    let path = "/api/skills/method/text";
    assert_eq!(status(&owner_get(&world, path)), "404");
    let mut config = world.config.clone();
    keep_pack(&mut config);
    world.live.replace(config, world.live.file());
    let response = owner_get(&world, path);
    assert_eq!(status(&response), "200");
    assert_eq!(
        serde_json::from_str::<Value>(body(&response)).unwrap(),
        json!({"name": "method", "text": "# Method\n\nFirst, look.\n"})
    );
    assert_eq!(status(&owner_get(&world, "/api/skills/other/text")), "404");
}

#[test]
fn skills_lists_the_last_read_pack_and_reports_when_unconfigured() {
    let world = world("skills-read", Duration::from_secs(5));
    let get = || {
        let response = owner_get(&world, "/api/skills");
        assert_eq!(status(&response), "200");
        serde_json::from_str::<Value>(body(&response)).unwrap()
    };
    let empty = get();
    assert_eq!(empty["configured"], false);
    assert_eq!(empty["version"], Value::Null);
    assert_eq!(empty["read_at"], Value::Null);
    assert_eq!(empty["skills"], json!([]));
    assert!(empty["roles"].is_array());
    assert!(empty["pipelines"].is_array());

    let mut config = world.config.clone();
    config.skills = Some(crate::config::Skills {
        repo: "example/pack".into(),
    });
    let dir = config.jobs.state.join("skills/example/pack");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("pack.json"), json!({
        "index": {"version": "abc123", "skills": [{"name": "method", "description": "A method", "size": 42, "files": []}], "problems": []},
        "read_at": 1234,
        "failing": null
    }).to_string()).unwrap();
    world.live.replace(config, world.live.file());
    let read = get();
    assert_eq!(read["configured"], true);
    assert_eq!(read["version"], "abc123");
    assert_eq!(read["read_at"], 1234);
    assert_eq!(
        read["skills"],
        json!([{"name": "method", "description": "A method", "bytes": 42}])
    );
    assert!(read["roles"].is_array());
    assert!(
        read["pipelines"]
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p["name"] == "default")
    );
}

#[test]
fn owner_changes_one_skill_without_losing_missing_selections() {
    let text = crate::config::testing::own_roles(&crate::config::testing::full("yard.db")).replace(
        "[roles.flywheel]",
        "[roles.flywheel]\nskills = { missing = \"always\" }",
    ) + "\n[skills]\nrepo = \"example/pack\"\n";
    let (world, phone) = enrolled_in(world_from(
        "skills-set",
        Duration::from_secs(5),
        None,
        Some(true),
        &text,
    ));
    let dir = world.config.jobs.state.join("skills/example/pack");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("pack.json"), json!({
        "index": {"version": "v1", "skills": [{"name": "method", "description": "A method", "size": 42, "files": []}], "problems": []},
        "read_at": 1234, "failing": null
    }).to_string()).unwrap();
    let path = "/api/skills/set";
    let send = |target: &str, skill: &str, value: &str| {
        let body = json!({"target": target, "skill": skill, "value": value}).to_string();
        let signature = sign(world.addr, &phone, path, &body);
        let answer = request(
            world.addr,
            Some(&phone.session),
            "POST",
            path,
            &body,
            Some(&signature),
        );
        (
            status(&answer).to_string(),
            serde_json::from_str::<Value>(body_of_response(&answer)).unwrap(),
        )
    };
    let unsigned = post_json(
        world.addr,
        &phone,
        path,
        &json!({"target":"roles.flywheel.skills", "skill":"method", "value":"always"}).to_string(),
    );
    assert_eq!(unsigned.0, "401");
    for value in ["useful", "always", "off"] {
        let (status, response) = send("roles.flywheel.skills", "method", value);
        assert_eq!(status, "200", "{response}");
        assert_eq!(response["event"]["by"], "owner");
        let response = owner_get(&world, "/api/skills");
        let read: Value = serde_json::from_str(body(&response)).unwrap();
        let role = read["roles"]
            .as_array()
            .unwrap()
            .iter()
            .find(|role| role["name"] == "flywheel")
            .unwrap();
        assert_eq!(role["skills"]["missing"], "always");
        assert_eq!(
            role["skills"]["method"],
            if value == "off" {
                Value::Null
            } else {
                json!(value)
            }
        );
        let settings: Value =
            serde_json::from_str(body(&owner_get(&world, "/api/settings"))).unwrap();
        let row = settings["operating"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["key"] == "roles.flywheel.skills")
            .unwrap();
        assert_eq!(
            row["value"]["method"],
            if value == "off" {
                Value::Null
            } else {
                json!(value)
            }
        );
    }
    assert_eq!(send("roles.flywheel.skills", "missing", "useful").0, "400");
    assert_eq!(send("roles.flywheel.skills", "missing", "off").0, "200");
    assert_eq!(
        send("pipeline.default.build.skills", "method", "always").0,
        "200"
    );
    let read: Value = serde_json::from_str(body(&owner_get(&world, "/api/skills"))).unwrap();
    let pipeline = read["pipelines"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["name"] == "default")
        .unwrap();
    let node = pipeline["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|n| n["name"] == "build")
        .unwrap();
    assert_eq!(node["skills"]["method"], "always");

    let (empty, phone) = enrolled("skills-no-pack");
    let payload =
        json!({"target":"roles.flywheel.skills", "skill":"method", "value":"always"}).to_string();
    let signature = sign(empty.addr, &phone, path, &payload);
    let response = request(
        empty.addr,
        Some(&phone.session),
        "POST",
        path,
        &payload,
        Some(&signature),
    );
    assert_eq!(status(&response), "400");
}

fn body_of_response(response: &str) -> &str {
    body(response)
}

#[test]
fn a_post_stores_the_skills_it_brings_or_is_refused_whole() {
    let (world, phone) = enrolled("skills-posts");
    let send = |path: &str, body: Value| post_json(world.addr, &phone, path, &body.to_string());
    let posts = || world.store.write_seq().unwrap();
    let refused = |names: &[&str], cause: &str| {
        let before = posts();
        let (status, value) = send("/api/topics", json!({"text": "Do it", "skills": names}));
        assert_eq!(status, "422", "{value}");
        assert!(value["error"].as_str().unwrap().contains(cause), "{value}");
        assert_eq!(posts(), before);
    };
    refused(&["method"], "[skills]");

    let mut config = world.config.clone();
    config.skills = Some(crate::config::Skills {
        repo: "example/pack".into(),
    });
    let dir = config.jobs.state.join("skills/example/pack");
    std::fs::create_dir_all(&dir).unwrap();
    let skill = |name: &str| json!({"name": name, "description": "d", "size": 1, "files": [{"path": "SKILL.md", "mode": "100644", "size": 1, "blob": "0123456789012345678901234567890123456789"}]});
    let skills: Vec<Value> = ["a", "b", "c", "d", "e", "method"].map(skill).into();
    std::fs::write(
        dir.join("pack.json"),
        json!({"index": {"version": "abc123", "skills": skills, "problems": []}, "read_at": 1234, "failing": null}).to_string(),
    )
    .unwrap();
    world.live.replace(config, world.live.file());
    refused(&["methd"], "no skill is named methd; nearest:");
    refused(&["a", "b", "c", "d", "e", "method"], "at most 5");

    let (status, value) = send(
        "/api/topics",
        json!({"text": "Do it", "skills": ["method"]}),
    );
    assert_eq!(status, "200", "{value}");
    let root = value["topic"].as_i64().unwrap();
    let reply = format!("/api/topics/{root}/reply");
    let (status, value) = send(&reply, json!({"text": "And this", "skills": ["a"]}));
    assert_eq!(status, "200", "{value}");

    let topic = owner_get(&world, &format!("/api/topics/{root}"));
    let topic: Value = serde_json::from_str(body(&topic)).unwrap();
    let brought: Vec<&Value> = topic["posts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|post| &post["skills"])
        .collect();
    assert_eq!(brought, [&json!(["method"]), &json!(["a"])]);

    // A ticket comment is a thread post.
    let ticket = crate::store::testing::ticket(&world.store, "one", &[]).id;
    let path = format!("/api/tickets/{ticket}/comments");
    let (status, value) = send(&path, json!({"text": "Note", "skills": ["b"]}));
    assert_eq!(status, "200", "{value}");
    let post = value["post"].as_i64().unwrap();
    assert_eq!(world.store.post_skills(&[post]).unwrap()[&post], ["b"]);
}
