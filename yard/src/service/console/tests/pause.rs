//! The break-glass pause page, `/pause` (console-api.md, The page's end):
//! served signed in or as its passkey sign-in, and the writes it makes, each
//! as `console/pause.js` makes it: a challenge, then the press.

use super::passkey::{Authenticator, enrolled_with, request, send_with};
use super::*;

/// A challenge for `body` at `path`, then the press carrying it.
fn press(world: &World, phone: &Authenticator, path: &str, body: &str) -> (String, Value) {
    let asked = json!({"method": "POST", "path": path, "body": body}).to_string();
    let answer = request(
        world.addr,
        Some(&phone.session),
        "POST",
        "/auth/challenge",
        &asked,
        None,
    );
    assert_eq!(status(&answer), "200", "{answer}");
    let id = serde_json::from_str::<Value>(self::body(&answer)).unwrap()["id"]
        .as_str()
        .unwrap()
        .to_string();
    let header = format!("X-Yard-Challenge: {id}\r\n");
    let answer = send_with(
        world.addr,
        Some(&phone.session),
        "POST",
        path,
        body,
        &header,
    );
    let value = serde_json::from_str(self::body(&answer)).unwrap_or(Value::Null);
    (status(&answer).to_string(), value)
}

fn launching(world: &World) -> Value {
    let system: Value = serde_json::from_str(body(&owner_get(world, "/api/system"))).unwrap();
    system["launching"].clone()
}

#[test]
fn the_pause_page_signs_in_first_and_then_shows_the_page() {
    let (world, phone) = enrolled_with("pause-page", false);
    let csp = "default-src 'none'; script-src 'self'; connect-src 'self'; \
               style-src 'unsafe-inline'; frame-ancestors 'none'; form-action 'none'; \
               base-uri 'none'";
    // No session: the passkey sign-in, with the page's own script.
    let answer = get(world.addr, "/pause");
    assert_eq!(status(&answer), "401", "{answer}");
    assert_eq!(header(&answer, "content-security-policy"), Some(csp));
    let page = body(&answer);
    assert!(page.contains("id=\"signin\""), "{page}");
    assert!(
        page.contains("<script src=\"/pause.js\"></script>"),
        "{page}"
    );
    assert!(!page.contains("id=\"pause\""), "{page}");
    // A session: the state line, the reason, Pause and Resume.
    let answer = request(world.addr, Some(&phone.session), "GET", "/pause", "", None);
    assert_eq!(status(&answer), "200", "{answer}");
    assert_eq!(header(&answer, "content-security-policy"), Some(csp));
    assert_eq!(header(&answer, "cache-control"), Some("no-cache"));
    let page = body(&answer);
    for id in ["state", "reason", "pause", "resume", "status"] {
        assert!(page.contains(&format!("id=\"{id}\"")), "{id}: {page}");
    }
    assert!(!page.contains("id=\"signin\""), "{page}");
    assert!(!page.to_lowercase().contains("console"), "{page}");
    // A session that is not live signs in again.
    let answer = request(world.addr, Some("not-a-session"), "GET", "/pause", "", None);
    assert_eq!(status(&answer), "401", "{answer}");
    let answer = get(world.addr, "/pause.js");
    assert_eq!(status(&answer), "200", "{answer}");
    assert_eq!(
        header(&answer, "content-type"),
        Some("text/javascript; charset=utf-8")
    );
    assert_eq!(body(&answer), super::super::actions::PAUSE_JS);
}

#[test]
fn the_pause_page_is_under_the_consoles_host_rule() {
    let (world, _) = enrolled_with("pause-host", false);
    let answer = send(
        world.addr,
        b"GET /pause HTTP/1.1\r\nHost: attacker.example\r\n\r\n",
    );
    assert_eq!(status(&answer), "421", "{answer}");
}

#[test]
fn the_page_pauses_with_a_reason_and_resumes_through_the_confirm_step() {
    let (world, phone) = enrolled_with("pause-writes", false);
    assert_eq!(launching(&world)["on"], true);

    let (code, value) = press(
        &world,
        &phone,
        "/api/actions/pause",
        r#"{"reason":"the app is down"}"#,
    );
    assert_eq!(code, "200", "{value}");
    let l = launching(&world);
    assert_eq!(l["on"], false, "{l}");
    assert_eq!(l["paused_by"], "owner", "{l}");
    assert_eq!(l["reason"], "the app is down", "{l}");
    assert!(l["since"].is_i64(), "{l}");

    // Resume asks first, naming the reason, and changes nothing.
    let (code, value) = press(&world, &phone, "/api/actions/resume", "{}");
    assert_eq!(code, "409", "{value}");
    assert_eq!(value["error"], "confirm", "{value}");
    assert!(
        value["detail"].to_string().contains("the app is down"),
        "{value}"
    );
    assert_eq!(launching(&world)["on"], false);
    // Confirmed, it resumes.
    let (code, value) = press(&world, &phone, "/api/actions/resume", r#"{"confirm":true}"#);
    assert_eq!(code, "200", "{value}");
    let l = launching(&world);
    assert_eq!(l["on"], true, "{l}");
    assert_eq!(l["reason"], Value::Null, "{l}");
}

#[test]
fn the_pages_writes_are_refused_without_a_session_or_from_another_origin() {
    let (world, phone) = enrolled_with("pause-refused", false);
    let asked = json!({"method": "POST", "path": "/api/actions/pause", "body": "{}"}).to_string();
    for (path, body) in [
        ("/auth/challenge", asked.as_str()),
        ("/api/actions/pause", "{}"),
    ] {
        let answer = request(world.addr, None, "POST", path, body, None);
        assert_eq!(status(&answer), "401", "{path}: {answer}");
        assert_eq!(
            serde_json::from_str::<Value>(self::body(&answer)).unwrap()["error"],
            "sign_in",
            "{answer}"
        );
    }
    let other = format!(
        "POST /api/actions/pause HTTP/1.1\r\nOrigin: http://attacker.example\r\n\
         Content-Type: application/json\r\nCookie: yard_session={}\r\nContent-Length: 2\r\n\r\n{{}}",
        phone.session
    );
    assert_eq!(status(&send(world.addr, other.as_bytes())), "403");
    assert!(!world.shared.lock().paused);
    assert_eq!(launching(&world)["on"], true);
}
