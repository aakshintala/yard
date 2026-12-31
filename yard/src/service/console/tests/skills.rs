//! The owner's read of the skills pack index.

use super::passkey::enrolled;
use super::writes::post_json;
use super::*;

#[test]
fn skills_lists_the_last_read_pack_and_reports_when_unconfigured() {
    let world = world("skills-read", Duration::from_secs(5));
    let get = || {
        let response = owner_get(&world, "/api/skills");
        assert_eq!(status(&response), "200");
        serde_json::from_str::<Value>(body(&response)).unwrap()
    };
    assert_eq!(
        get(),
        json!({"configured": false, "version": null, "read_at": null, "skills": []})
    );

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
    assert_eq!(
        get(),
        json!({"configured": true, "version": "abc123", "read_at": 1234, "skills": [{"name": "method", "description": "A method", "bytes": 42}]})
    );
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
