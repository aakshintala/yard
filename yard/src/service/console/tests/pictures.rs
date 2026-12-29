//! Pictures through a socket (console-api.md, Amendment 2026-12-05 (6)):
//! `POST` and `DELETE /api/picture` set and clear the owner's own, a bad
//! file stores nothing, `GET /api/pictures/{name}` serves one to a session
//! only, and nav carries each hash.

use super::passkey::enrolled_with;
use super::tickets::json_of;
use super::*;
use crate::store::PICTURE_MAX_BYTES;
use crate::store::picture_samples::{SVG, gif, jpeg, png};

/// `method` to `path` with `body` as it is, sent as `content_type` in
/// `session`: the answer's head as text and its body as bytes.
fn raw(
    world: &World,
    session: Option<&str>,
    method: &str,
    path: &str,
    content_type: &str,
    body: &[u8],
) -> (String, Vec<u8>) {
    let cookie = session.map_or(String::new(), |s| format!("Cookie: yard_session={s}\r\n"));
    let mut request = format!(
        "{method} {path} HTTP/1.1\r\nHost: {addr}\r\nOrigin: http://localhost:{port}\r\n\
         Content-Type: {content_type}\r\n{cookie}Content-Length: {length}\r\n\r\n",
        addr = world.addr,
        port = world.addr.port(),
        length = body.len(),
    )
    .into_bytes();
    request.extend(body);
    let mut stream = TcpStream::connect(world.addr).unwrap();
    stream.write_all(&request).unwrap();
    let mut answer = Vec::new();
    stream.read_to_end(&mut answer).unwrap();
    let at = answer.windows(4).position(|w| w == b"\r\n\r\n").unwrap() + 4;
    (
        String::from_utf8(answer[..at].to_vec()).unwrap(),
        answer[at..].to_vec(),
    )
}

/// The status and JSON reply of a picture write.
fn picture_write(
    world: &World,
    session: &str,
    method: &str,
    kind: &str,
    bytes: &[u8],
) -> (String, Value) {
    let (head, body) = raw(world, Some(session), method, "/api/picture", kind, bytes);
    (
        status(&head).to_string(),
        serde_json::from_slice(&body).unwrap(),
    )
}

const BYTES: &str = "application/octet-stream";

#[test]
fn the_owner_sets_and_clears_only_their_own_picture_and_a_bad_file_stores_nothing() {
    let (world, phone) = enrolled_with("pictures-owner", false);
    assert_eq!(json_of(&world, "/api/nav")["owner"]["picture"], Value::Null);
    let first = png(200, 200);
    let (code, set) = picture_write(&world, &phone.session, "POST", BYTES, &first);
    assert_eq!(code, "200", "{set}");
    let hash = set["picture"].as_str().unwrap().to_string();
    let nav = json_of(&world, "/api/nav");
    assert_eq!(nav["owner"]["picture"], hash.as_str());
    // The owner's own: no role's picture is set.
    for (role, entry) in nav["roles"].as_object().unwrap() {
        assert_eq!(entry["picture"], Value::Null, "{role}");
    }
    let mut large = png(200, 200);
    large.resize(PICTURE_MAX_BYTES + 100 * 1024, 0);
    // A 600 KB file is read and measured; 2 MiB is over the route's body
    // cap and is refused from its declared length: the same refusal.
    let mut over = png(200, 200);
    over.resize(600 * 1024, 0);
    let mut photo = png(200, 200);
    photo.resize(2 << 20, 0);
    for (bytes, why) in [
        (gif(), "type"),
        (SVG.to_vec(), "type"),
        (large, "size"),
        (over, "size"),
        (photo, "size"),
        (png(2000, 200), "dimensions"),
        (jpeg(32, 32), "dimensions"),
    ] {
        let (code, refused) = picture_write(&world, &phone.session, "POST", BYTES, &bytes);
        assert_eq!(
            (code.as_str(), &refused["error"]),
            ("400", &json!(why)),
            "{refused}"
        );
        assert!(refused["detail"].as_str().is_some_and(|d| !d.is_empty()));
        if why == "size" {
            let detail = refused["detail"].as_str().unwrap();
            assert!(detail.ends_with("the most is 512 KB"), "{detail}");
        }
    }
    // A header naming an image type does not make the bytes one, and is not
    // taken in place of the bytes.
    for kind in ["image/png", "application/json", "text/plain"] {
        let (code, _) = picture_write(&world, &phone.session, "POST", kind, &jpeg(100, 100));
        assert_eq!(code, "415", "{kind}");
    }
    assert_eq!(world.store.picture("owner").unwrap().unwrap().bytes, first);
    assert_eq!(world.store.picture_hashes().unwrap().len(), 1);
    // Without a session nothing is written.
    let (head, _) = raw(&world, None, "POST", "/api/picture", BYTES, &jpeg(100, 100));
    assert_eq!(status(&head), "401");
    let (head, _) = raw(&world, None, "DELETE", "/api/picture", BYTES, b"");
    assert_eq!(status(&head), "401");
    assert_eq!(world.store.picture("owner").unwrap().unwrap().bytes, first);
    let (code, cleared) = picture_write(&world, &phone.session, "DELETE", BYTES, b"");
    assert_eq!(code, "200", "{cleared}");
    assert_eq!(world.store.picture("owner").unwrap(), None);
    assert_eq!(json_of(&world, "/api/nav")["owner"]["picture"], Value::Null);
    let (head, _) = raw(
        &world,
        Some(&phone.session),
        "GET",
        "/api/picture",
        BYTES,
        b"",
    );
    assert_eq!(status(&head), "405");
}

#[test]
fn nav_gives_each_roles_display_name_or_none() {
    let (world, _phone) = enrolled_with("role-name-nav", false);
    world
        .store
        .set_role_name("flywheel", "Lantern", &["flywheel"])
        .unwrap();
    let nav = json_of(&world, "/api/nav");
    for (role, entry) in nav["roles"].as_object().unwrap() {
        let name = match role.as_str() {
            "flywheel" => json!("Lantern"),
            _ => Value::Null,
        };
        assert_eq!(entry.get("name"), Some(&name), "{role}");
    }
}

#[test]
fn a_picture_is_served_with_its_headers_to_a_session_only_and_nav_carries_its_hash() {
    let (world, phone) = enrolled_with("pictures-read", false);
    let bytes = jpeg(300, 300);
    let set = world
        .store
        .set_picture("flywheel", &bytes, "flywheel")
        .unwrap();
    let nav = json_of(&world, "/api/nav");
    assert_eq!(nav["roles"]["flywheel"]["picture"], set.hash.as_str());
    let path = format!("/api/pictures/flywheel?v={}", set.hash);
    let (head, body) = raw(&world, Some(&phone.session), "GET", &path, BYTES, b"");
    assert_eq!(status(&head), "200", "{head}");
    assert_eq!(body, bytes);
    assert_eq!(header(&head, "content-type"), Some("image/jpeg"));
    assert_eq!(header(&head, "x-content-type-options"), Some("nosniff"));
    assert_eq!(header(&head, "content-disposition"), Some("inline"));
    assert_eq!(
        header(&head, "cache-control"),
        Some("private, max-age=31536000, immutable")
    );
    // An old hash is not cached as if it were this picture.
    let (head, _) = raw(
        &world,
        Some(&phone.session),
        "GET",
        "/api/pictures/flywheel?v=old",
        BYTES,
        b"",
    );
    assert_eq!(header(&head, "cache-control"), Some("no-store"));
    // No session, or a session that is not live: refused, no bytes.
    for session in [None, Some("not-a-session")] {
        let (head, body) = raw(&world, session, "GET", &path, BYTES, b"");
        assert_eq!(status(&head), "401", "{head}");
        assert!(!body.windows(bytes.len()).any(|w| w == bytes));
    }
    let (head, _) = raw(
        &world,
        Some(&phone.session),
        "GET",
        "/api/pictures/surveyor",
        BYTES,
        b"",
    );
    assert_eq!(status(&head), "404");
}

#[test]
fn a_close_up_is_served_with_small_and_nav_carries_both_hashes() {
    let (world, phone) = enrolled_with("pictures-close-up", false);
    let (full, close) = (jpeg(300, 300), png(128, 128));
    let set = world
        .store
        .set_picture("flywheel", &full, "flywheel")
        .unwrap();
    let get = |path: &str| raw(&world, Some(&phone.session), "GET", path, BYTES, b"");
    let nav = json_of(&world, "/api/nav");
    assert_eq!(nav["roles"]["flywheel"].get("small"), Some(&Value::Null));
    let (head, _) = get("/api/pictures/flywheel?small=1");
    assert_eq!(status(&head), "404");
    let small = world
        .store
        .set_small_picture("flywheel", &close, "flywheel")
        .unwrap();
    let nav = json_of(&world, "/api/nav");
    assert_eq!(nav["roles"]["flywheel"]["picture"], set.hash.as_str());
    assert_eq!(nav["roles"]["flywheel"]["small"], small.hash.as_str());
    let (head, body) = get(&format!("/api/pictures/flywheel?small=1&v={}", small.hash));
    assert_eq!(status(&head), "200", "{head}");
    assert_eq!(body, close);
    assert_eq!(header(&head, "content-type"), Some("image/png"));
    assert_eq!(
        header(&head, "cache-control"),
        Some("private, max-age=31536000, immutable")
    );
    // The full picture's hash does not name the close-up.
    let (head, _) = get(&format!("/api/pictures/flywheel?small=1&v={}", set.hash));
    assert_eq!(header(&head, "cache-control"), Some("no-store"));
    let (_, body) = get(&format!("/api/pictures/flywheel?v={}", set.hash));
    assert_eq!(body, full);
}
