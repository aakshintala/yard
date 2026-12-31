//! A post's page in the thread read and its own route, with pages on and off.

use super::passkey::enrolled_with;
use super::threads::write;
use super::*;
use crate::store::{FilledPage, NewPost, PostKind};

#[test]
fn an_older_app_reads_the_page_as_text_and_the_setting_hides_only_the_page() {
    for on in [true, false] {
        let (world, phone) = enrolled_with(&format!("post-page-{on}"), false);
        let set = json!({"key": "service.pages", "value": on, "why": "a test"});
        let (status, answer) = write(&world, &phone, "/api/settings", &set);
        assert_eq!(status, "200", "{answer}");
        let store = Store::open(&world.config.database, world.clock.clone())
            .unwrap()
            .with_routing(world.config.park_routing());
        let question = json!({
            "topic": "yard", "keep_list": false, "title": "Ship?", "context": ["Ready."],
            "options": [], "recommendation": "Yes.",
        });
        let page = json!({"v": 1, "title": "Report", "parts": [], "filled_at": 5});
        let post = |kind, body: String| {
            let post = store
                .insert_old_post(&NewPost {
                    sender: "surveyor".into(),
                    addressee: Some("owner".into()),
                    kind,
                    ticket: None,
                    reply_to: None,
                    body,
                })
                .unwrap();
            let kept = FilledPage {
                json: page.clone(),
                text: "Report\n```\nTotal: 3".into(),
            };
            store.put_page(&post, &kept).unwrap();
            post.id
        };
        let message = post(PostKind::Post, "Look".into());
        let asked = post(PostKind::Question, question.to_string());
        let shown = "````text\nReport\n```\nTotal: 3\n````";
        let read = |path: String| {
            let answer = owner_get(&world, &path);
            let value: Value = serde_json::from_str(body(&answer)).unwrap_or_default();
            (super::status(&answer).to_string(), value)
        };

        let (_, thread) = read(format!("/api/topics/{message}"));
        assert_eq!(thread["posts"][0]["text"], format!("Look\n\n{shown}"));
        assert_eq!(thread["posts"][0]["page_text"], shown);
        assert_eq!(thread["posts"][0]["page"], on);
        let (_, thread) = read(format!("/api/topics/{asked}"));
        for question in [&thread["question"], &thread["posts"][0]["question"]] {
            assert_eq!(question["context"], json!(["Ready.", shown]));
        }
        let (status, got) = read(format!("/api/posts/{message}/page"));
        match on {
            true => assert_eq!((status.as_str(), got), ("200", page)),
            false => assert_eq!(status, "404"),
        }
    }
}
