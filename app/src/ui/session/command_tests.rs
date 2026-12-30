use std::sync::Arc;

use rune::{Key, Runtime};
use serde_json::json;

use super::super::tests::{
    ENDED, expanded, frames, home, inside, last, opened, page, settled, shows, ticked,
};
use super::super::{State, open};
use super::*;
use crate::fixtures::Fake;
use crate::ui_tests::{PHONE, WIDE, compare, press, read, rect, texts, until};

fn plain(did: &str, what: &str) -> Call {
    Call {
        did: did.into(),
        what: what.into(),
        rest: String::new(),
        parts: Vec::new(),
    }
}

fn with(rest: &str, call: Call) -> Call {
    Call {
        rest: rest.into(),
        ..call
    }
}

fn edited(did: &str, what: &str, parts: Vec<Part>) -> Call {
    Call {
        parts,
        ..plain(did, what)
    }
}

/// Each input as its harness's stream gives it (yard/harness/src, tests/streams).
#[test]
fn each_harnesss_input_says_what_was_done() {
    // Claude.
    assert_eq!(
        call(
            "Bash",
            r#"{"command":"cargo test","description":"Run the tests"}"#
        ),
        with("description: Run the tests", plain("Ran", "cargo test"))
    );
    assert_eq!(
        call("Read", r#"{"file_path":"src/a.rs","offset":10,"limit":20}"#),
        with("limit: 20\noffset: 10", plain("Read", "src/a.rs"))
    );
    let edit =
        r#"{"replace_all":false,"file_path":"src/a.rs","old_string":"a\nb","new_string":"c"}"#;
    let lines = vec![Part::Old("a\nb".into()), Part::New("c".into())];
    assert_eq!(
        call("Edit", edit),
        with("replace_all: false", edited("Edited", "src/a.rs", lines))
    );
    let write = r#"{"file_path":"src/a.rs","content":"fn a() {}\n"}"#;
    assert_eq!(
        call("Write", write),
        edited("Wrote", "src/a.rs", vec![Part::Text("fn a() {}\n".into())])
    );

    // Cursor.
    let shell = r#"{"command":"python3 test_calc.py","workingDirectory":"","timeout":30000,"simpleCommands":["python3"]}"#;
    let rest = "simpleCommands: [\"python3\"]\ntimeout: 30000\nworkingDirectory: ";
    assert_eq!(
        call("shell", shell),
        with(rest, plain("Ran", "python3 test_calc.py"))
    );
    assert_eq!(
        call("read", r#"{"path":"calc.py"}"#),
        plain("Read", "calc.py")
    );
    let edit = r#"{"path":"calc.py","streamContent":"    return a + b"}"#;
    assert_eq!(
        call("edit", edit),
        edited(
            "Edited",
            "calc.py",
            vec![Part::Text("    return a + b".into())]
        )
    );
    let glob = r#"{"globPattern":"**/calc.py"}"#;
    assert_eq!(call("glob", glob), plain("glob", glob));

    // Muse gives a shell's command, and no input for its other tools.
    assert_eq!(
        call("bash", r#"{"command":"echo hi"}"#),
        plain("Ran", "echo hi")
    );
    assert_eq!(call("read", ""), plain("read", ""));

    // Fiber.
    assert_eq!(call("shell", r#"{"command":"ls"}"#), plain("Ran", "ls"));
    assert_eq!(
        call("read", r#"{"path":"src/a.rs"}"#),
        plain("Read", "src/a.rs")
    );
}

/// A field the row has no use for because another says the same is still shown.
#[test]
fn a_field_that_another_stands_in_for_is_kept() {
    let read = r#"{"file_path":"a.rs","path":"b.rs"}"#;
    assert_eq!(
        call("Read", read),
        with("path: b.rs", plain("Read", "a.rs"))
    );
    let edit = r#"{"path":"a.rs","old_string":"a","new_string":"b","content":"c"}"#;
    let lines = vec![Part::Old("a".into()), Part::New("b".into())];
    assert_eq!(
        call("Edit", edit),
        with("content: c", edited("Edited", "a.rs", lines))
    );
    let edit = r#"{"path":"a.rs","old_string":"a","content":"c"}"#;
    assert_eq!(
        call("Edit", edit),
        with(
            "old_string: a",
            edited("Edited", "a.rs", vec![Part::Text("c".into())])
        )
    );
}

#[test]
fn input_that_is_cut_unreadable_or_of_another_shape_is_kept_as_it_is() {
    for (name, input) in [
        ("Bash", r#"{"command":"cargo te"#),
        ("Write", r#"{"content":"fn a() {}\nfn b"#),
        ("Bash", "cargo test"),
        ("Bash", r#"["cargo","test"]"#),
        ("Bash", r#"{"command":["cargo","test"]}"#),
        ("Bash", r#"{"command":"  "}"#),
        ("Read", r#"{"pattern":"x"}"#),
        ("Edit", r#"{"file_path":"a.rs","old_string":"a"}"#),
        ("Edit", r#"{"old_string":"a","new_string":"b"}"#),
        ("Write", r#"{"file_path":"a.rs"}"#),
        ("NewTool", r#"{"command":"cargo test"}"#),
    ] {
        assert_eq!(call(name, input), plain(name, input));
    }
}

#[test]
fn a_row_says_the_first_line_with_words_and_no_more_than_it_needs() {
    assert_eq!(first("\n  \n  cd app\ncargo test"), "cd app");
    assert_eq!(first(""), "");
    let long = "é".repeat(ROW_CHARS + 1);
    assert_eq!(first(&long), format!("{}…", "é".repeat(ROW_CHARS)));
    assert_eq!(first(&long[2..]), long[2..]);
}

/// Tool event `n`: `name` called with `input`, which answered `result`.
pub(in crate::ui::session) fn tool(
    n: i64,
    name: &str,
    input: &str,
    result: &str,
    failed: bool,
    left_out: u64,
) -> Value {
    let meta = json!({"name": name, "result": result, "failed": failed, "left_out": left_out});
    json!({"run": 21, "n": n, "at": 1765380600000_i64 + n, "kind": "tool", "text": input, "meta": meta})
}

pub(in crate::ui::session) fn said(n: i64) -> Value {
    json!({"run": 21, "n": n, "at": 1765380600000_i64 + n, "kind": "said", "text": "A line of the log.", "meta": {}})
}

pub(in crate::ui::session) fn serve(fake: &Fake, tail: &str, ended: Option<i64>, events: &[Value]) {
    let mut run =
        serde_json::from_str::<Value>(crate::fixtures::sessions::RUNS[2].1).unwrap()["run"].clone();
    run["id"] = json!(21);
    run["ended_at"] = json!(ended);
    fake.serve(
        &format!("/api/sessions/21/events{tail}"),
        json!({"run": run, "events": events}).to_string(),
    );
}

/// Run 21, ended, with `events`, drawn on the phone.
pub(in crate::ui::session) fn ran(events: &[Value]) -> Runtime<State> {
    let fake = Arc::new(Fake::console());
    serve(&fake, "", ENDED, events);
    let mut rt = opened(&fake, PHONE, 21, true);
    frames(&mut rt);
    rt
}

/// Run 21 with `events` opened by a search hit in event `n`.
pub(in crate::ui::session) fn hit(n: i64, events: &[Value]) -> Runtime<State> {
    let fake = Arc::new(Fake::console());
    serve(&fake, "", ENDED, events);
    let mut rt = home(&fake, PHONE, true);
    rt.update(move |st, _| open(st, 21, Some(n)));
    until(&mut rt, settled);
    frames(&mut rt);
    rt
}

pub(in crate::ui::session) fn toggle(rt: &mut Runtime<State>, n: i64) {
    rt.click(&format!("command-{n}"));
    frames(rt);
}

/// Opens or folds the group whose first command is `id`.
pub(in crate::ui::session) fn fold_group(rt: &mut Runtime<State>, id: i64) {
    rt.click(&format!("group-{id}"));
    frames(rt);
}

/// The texts of event `n`, top to bottom, without its time.
fn said_by(rt: &Runtime<State>, n: i64) -> Vec<String> {
    let inside = format!("event-{n}/");
    let all = rt
        .elements()
        .into_iter()
        .filter(|e| e.path.contains(&inside))
        .filter_map(|e| e.text);
    all.skip(1).collect()
}

fn label(rt: &Runtime<State>, n: i64) -> String {
    let key = format!("command-{n}");
    rt.elements()
        .into_iter()
        .find(|e| e.path.ends_with(&key))
        .and_then(|e| e.label)
        .unwrap_or_default()
}

pub(in crate::ui::session) const EDIT: &str = r#"{"file_path":"src/parser.rs","old_string":"let n = 1;\nlet m = n;","new_string":"let n = 2;"}"#;

fn some() -> Vec<Value> {
    vec![
        said(0),
        tool(
            1,
            "Edit",
            EDIT,
            "The file src/parser.rs has been updated.",
            false,
            0,
        ),
        tool(
            2,
            "Bash",
            r#"{"command":"cargo test parser"}"#,
            "running 3 tests\ntest parser::empty ... FAILED",
            true,
            1412,
        ),
        tool(
            3,
            "Grep",
            r#"{"pattern":"fn parse","path":"src"}"#,
            "src/parser.rs",
            false,
            0,
        ),
    ]
}

fn draws(size: (f32, f32), name: &str) {
    let fake = Arc::new(Fake::console());
    serve(&fake, "", ENDED, &some());
    let mut rt = opened(&fake, size, 21, true);
    fold_group(&mut rt, 1);
    toggle(&mut rt, 1);
    toggle(&mut rt, 2);
    compare(&mut rt, name);
}

#[test]
fn an_edit_and_a_failed_command_draw_open_on_the_phone() {
    draws(PHONE, "session-commands-390");
}

#[test]
fn an_edit_and_a_failed_command_draw_open_wide() {
    draws(WIDE, "session-commands-1200");
}

#[test]
fn a_command_folds_to_a_named_button_that_the_keyboard_opens() {
    let mut rt = ran(&some());
    fold_group(&mut rt, 1);
    assert_eq!(said_by(&rt, 2), ["Ran cargo test parser", "Failed"]);
    assert_eq!(
        said_by(&rt, 3),
        [r#"Grep {"pattern":"fn parse","path":"src"}"#]
    );
    assert_eq!(label(&rt, 1), "Edited src/parser.rs");
    assert_eq!(label(&rt, 2), "Ran cargo test parser, Failed");
    assert_eq!(expanded(&rt, "command-2"), Some(false));
    let focused = |rt: &Runtime<State>| {
        rt.elements()
            .iter()
            .any(|e| e.focused && e.path.ends_with("command-2"))
    };
    for _ in 0..30 {
        if focused(&rt) {
            break;
        }
        press(&mut rt, Key::Tab);
    }
    assert!(focused(&rt), "Tab reaches it");
    press(&mut rt, Key::Text(" ".into()));
    frames(&mut rt);
    assert_eq!(expanded(&rt, "command-2"), Some(true));
    let output = "running 3 tests\ntest parser::empty ... FAILED";
    let all = [
        "Ran cargo test parser",
        "Failed",
        "cargo test parser",
        output,
        "1,412 more bytes were not kept",
    ];
    assert_eq!(said_by(&rt, 2), all);
    press(&mut rt, Key::Text(" ".into()));
    frames(&mut rt);
    assert_eq!(expanded(&rt, "command-2"), Some(false));
    assert!(!shows(&rt, output));
    let pressed = rt.accessibility_action_by_role(
        "button",
        "Ran cargo test parser, Failed",
        rune::rune_a11y::Action::Click,
        None,
    );
    assert_eq!(pressed, Ok(true));
    frames(&mut rt);
    assert_eq!(expanded(&rt, "command-2"), Some(true));
}

#[test]
fn an_edit_opens_to_its_old_and_new_lines_then_its_output_even_when_it_failed() {
    let failure = "String to replace not found in file.";
    let mut rt = ran(&[tool(1, "Edit", EDIT, failure, true, 0)]);
    assert_eq!(said_by(&rt, 1), ["Edited src/parser.rs", "Failed"]);
    toggle(&mut rt, 1);
    let opened = [
        "src/parser.rs",
        "− let n = 1;\n− let m = n;",
        "+ let n = 2;",
        failure,
    ];
    assert_eq!(said_by(&rt, 1)[2..], opened);
}

#[test]
fn a_cursor_edit_and_a_write_open_to_their_text_with_no_marks() {
    let edit = r#"{"path":"calc.py","streamContent":"    return a + b"}"#;
    let write = r#"{"file_path":"notes.md","content":"One\nTwo"}"#;
    let mut rt = ran(&[
        tool(1, "edit", edit, "updated", false, 0),
        tool(2, "Write", write, "", false, 0),
    ]);
    fold_group(&mut rt, 1);
    toggle(&mut rt, 1);
    toggle(&mut rt, 2);
    assert_eq!(
        said_by(&rt, 1),
        ["Edited calc.py", "calc.py", "    return a + b", "updated"]
    );
    assert_eq!(
        said_by(&rt, 2),
        ["Wrote notes.md", "notes.md", "One\nTwo"],
        "empty output adds nothing"
    );
}

#[test]
fn a_command_of_several_lines_is_one_line_until_it_opens() {
    let command = format!("\ncd app\ncargo test {}", "x".repeat(200));
    let long = format!("echo {}", "y ".repeat(300));
    let input = |c: &str| json!({ "command": c }).to_string();
    let mut rt = ran(&[
        tool(1, "Bash", &input(&command), "", false, 0),
        tool(2, "Bash", &input(&long), "", false, 0),
    ]);
    fold_group(&mut rt, 1);
    assert_eq!(said_by(&rt, 1), ["Ran cd app"]);
    assert_eq!(label(&rt, 1), "Ran cd app");
    assert_eq!(
        rect(&rt, "command-1")[3],
        rect(&rt, "command-2")[3],
        "both are one line high"
    );
    toggle(&mut rt, 1);
    assert_eq!(said_by(&rt, 1), ["Ran cd app", &command]);
}

/// What the row of command `n` draws, "…" and all.
fn drawn(rt: &Runtime<State>, n: i64) -> String {
    rt.element_details(&format!("command-words-{n}"))
        .and_then(|d| d.displayed_text().map(str::to_owned))
        .unwrap_or_default()
}

#[test]
fn a_rows_name_is_the_words_it_draws_at_any_width() {
    let events = [
        tool(
            1,
            "Bash",
            &json!({"command": "cargo test --locked --lib ".repeat(20)}).to_string(),
            "",
            false,
            0,
        ),
        tool(
            2,
            "Read",
            &json!({"file_path": "a_long_directory/".repeat(4)}).to_string(),
            "",
            true,
            0,
        ),
        tool(
            3,
            "Bash",
            &json!({"command": "écho 👩‍👩‍👧 日本語 ".repeat(9)}).to_string(),
            "",
            false,
            0,
        ),
        tool(
            4,
            &"a_tool_with_a_long_name_".repeat(6),
            r#"{"id":1}"#,
            "",
            false,
            0,
        ),
        tool(5, "Bash", r#"{"command":"ls"}"#, "", false, 0),
    ];
    let mut rt = hit(2, &events);
    let mut phone = Vec::new();
    for size in [PHONE, (320.0, 568.0), (500.5, 800.0), WIDE, PHONE] {
        rt.set_viewport(size, 2.0);
        frames(&mut rt);
        for n in 1..=5 {
            let failed = if n == 2 { ", Failed" } else { "" };
            assert_eq!(
                label(&rt, n),
                format!("{}{failed}", drawn(&rt, n)),
                "command {n} at {size:?}"
            );
            assert_eq!(
                drawn(&rt, n).ends_with('…'),
                n != 5 && (n != 2 || size != WIDE),
                "command {n} at {size:?}"
            );
        }
        if size == PHONE {
            phone.push(label(&rt, 1));
        } else if size == WIDE {
            assert!(
                label(&rt, 1).len() > phone[0].len(),
                "a wider row says more"
            );
        }
    }
    assert_eq!(phone[0], phone[1]);
    assert!(phone[0].chars().count() < 60, "{}", phone[0]);

    // Larger text wraps, so the row draws all its words; back at the first size it is cut again.
    rt.set_system_text_scale(2.0);
    frames(&mut rt);
    let whole = format!("Read {}, Failed", "a_long_directory/".repeat(4));
    assert_eq!(label(&rt, 2), whole);
    rt.set_system_text_scale(1.0);
    frames(&mut rt);
    assert_eq!(label(&rt, 1), phone[0]);
}

#[test]
fn cut_input_and_an_unknown_tool_show_as_they_are() {
    let cut = "{\"content\":\"One\\nTwo";
    let input = r#"{"globPattern":"**/calc.py"}"#;
    let mut rt = ran(&[
        tool(1, "Write", cut, "", false, 1),
        tool(2, "glob", input, "./calc.py", false, 0),
    ]);
    fold_group(&mut rt, 1);
    assert_eq!(said_by(&rt, 1), [format!("Write {cut}")]);
    toggle(&mut rt, 1);
    toggle(&mut rt, 2);
    assert_eq!(
        said_by(&rt, 1),
        [&format!("Write {cut}"), cut, "1 more byte was not kept"]
    );
    assert_eq!(
        said_by(&rt, 2),
        [&format!("glob {input}"), input, "./calc.py"]
    );
}

#[test]
fn a_long_tool_name_keeps_its_row_to_one_line_and_large_text_overlaps_nothing() {
    let name = "mcp__a_connector_with_a_long_name__and_a_tool_with_a_long_name";
    let events = [
        tool(1, name, r#"{"id":1}"#, "", true, 0),
        tool(2, "Bash", r#"{"command":"cargo test parser"}"#, "", true, 0),
    ];
    let mut rt = ran(&events);
    fold_group(&mut rt, 1);
    assert_eq!(rect(&rt, "command-1")[3], rect(&rt, "command-2")[3]);
    for scale in [2.0, 3.0] {
        rt.set_system_text_scale(scale);
        frames(&mut rt);
        for row in ["command-1", "command-2"] {
            let [x, y, w, h] = rect(&rt, row);
            let inside = format!("{row}/");
            let parts = rt
                .elements()
                .into_iter()
                .filter(|e| e.path.contains(&inside) && (e.text.is_some() || e.role == "icon"));
            let parts: Vec<[f32; 4]> = parts.map(|e| e.rect).collect();
            assert_eq!(
                parts.len(),
                4,
                "the time, what was done, Failed and the arrow"
            );
            for (i, a) in parts.iter().enumerate() {
                let within = a[0] >= x - 0.5
                    && a[0] + a[2] <= x + w + 0.5
                    && a[1] >= y - 0.5
                    && a[1] + a[3] <= y + h + 0.5;
                assert!(within, "{row} at {scale}: {a:?}");
                for b in &parts[i + 1..] {
                    let apart = a[0] + a[2] <= b[0]
                        || b[0] + b[2] <= a[0]
                        || a[1] + a[3] <= b[1]
                        || b[1] + b[3] <= a[1];
                    assert!(apart, "{row} at {scale}: {a:?} {b:?}");
                }
            }
        }
    }
}

/// A job that reads its own ticket's run gets a tool's name and nothing else.
#[test]
fn a_command_known_by_its_name_alone_has_nothing_to_open() {
    let mut event = tool(1, "Bash", "", "", false, 0);
    event["meta"] = json!({"name": "Bash"});
    let rt = ran(&[event]);
    assert_eq!(said_by(&rt, 1), ["Bash"]);
    assert_eq!(expanded(&rt, "command-1"), None);
}

#[test]
fn a_search_hit_in_a_folded_commands_output_opens_and_marks_it() {
    let mut events: Vec<Value> = (0..40).map(said).collect();
    events.push(tool(
        40,
        "Bash",
        r#"{"command":"ls"}"#,
        "a.rs\nzebra.rs",
        false,
        0,
    ));
    events.push(tool(
        41,
        "Bash",
        r#"{"command":"pwd"}"#,
        "elsewhere",
        false,
        0,
    ));
    events.extend((42..80).map(said));
    let mut rt = hit(40, &events);
    assert!(shows(&rt, "a.rs\nzebra.rs"), "{:?}", texts(&rt));
    assert!(!shows(&rt, "elsewhere"), "other commands stay folded");
    assert_eq!(
        (expanded(&rt, "command-40"), expanded(&rt, "command-41")),
        (Some(true), Some(false))
    );
    assert!(inside(&rt, "event-40"), "{:?}", rect(&rt, "event-40"));
    assert_eq!(read(&mut rt, |st| page(st).unwrap().mark), Some(40));
    let (hit, other) = (rect(&rt, "command-40"), rect(&rt, "command-41"));
    assert!(
        hit[0] > other[0],
        "the mark's fill sets it in: {hit:?} {other:?}"
    );
}

#[test]
fn a_search_hit_in_the_part_of_a_command_its_row_cuts_off_shows_it_from_its_line() {
    // Taller than the phone, open.
    let command = format!("cat <<EOF\n{}zebra\nEOF", "a line of the file\n".repeat(80));
    let mut events: Vec<Value> = (0..40).map(said).collect();
    events.push(tool(
        40,
        "Bash",
        &json!({ "command": command }).to_string(),
        "",
        false,
        0,
    ));
    events.extend((41..80).map(said));
    let mut rt = hit(40, &events);
    assert!(shows(&rt, &command), "{:?}", texts(&rt));
    assert!(inside(&rt, "command-40"), "{:?}", rect(&rt, "command-40"));
    let (view, event) = (rect(&rt, "session-events"), rect(&rt, "event-40"));
    assert!(event[3] > view[3], "it is taller than the page");
    assert!(
        event[1] < view[1] + 100.0,
        "it is read from its line down: {event:?}"
    );
    assert_eq!(read(&mut rt, |st| page(st).unwrap().mark), Some(40));
}

/// The search reads the whole stored input, so a hit may be in a field the row doesn't say.
#[test]
fn a_search_hit_in_any_other_field_of_a_known_input_is_shown() {
    let edit = r#"{"replace_all":true,"file_path":"a.rs","old_string":"a","new_string":"b"}"#;
    for (name, input, opened) in [
        (
            "Read",
            r#"{"file_path":"a.rs","offset":1200,"limit":40}"#,
            &["a.rs", "limit: 40\noffset: 1200", "out"][..],
        ),
        (
            "Edit",
            edit,
            &["a.rs", "replace_all: true", "− a", "+ b", "out"],
        ),
        (
            "Bash",
            r#"{"command":"ls","description":"Find the zebra"}"#,
            &["ls", "description: Find the zebra", "out"],
        ),
    ] {
        let mut events: Vec<Value> = (0..40).map(said).collect();
        events.push(tool(40, name, input, "out", false, 0));
        let rt = hit(40, &events);
        assert_eq!(said_by(&rt, 40)[1..], *opened);
        assert!(inside(&rt, "event-40"), "{:?}", rect(&rt, "event-40"));
    }
}

#[test]
fn a_refresh_keeps_opened_commands_and_the_readers_place() {
    for higher in [false, true] {
        let fake = Arc::new(Fake::console());
        let bash = |n, out: &str| tool(n, "Bash", r#"{"command":"ls"}"#, out, false, 0);
        let mut events: Vec<Value> = (0..80).map(said).collect();
        events[10] = bash(10, "first.rs");
        events[78] = bash(78, "second.rs");
        serve(&fake, "", None, &events);
        let mut rt = opened(&fake, PHONE, 21, true);
        frames(&mut rt);
        toggle(&mut rt, 78);
        rt.update(|_, tx| tx.scroll_into_view("command-10"));
        frames(&mut rt);
        toggle(&mut rt, 10);
        if !higher {
            let view = rect(&rt, "session-events");
            rt.wheel(view[0] + view[2] / 2.0, view[1] + view[3] / 2.0, -9000.0);
            frames(&mut rt);
        }
        let before = rect(&rt, "command-10");
        serve(&fake, "?after=79", None, &[bash(80, "third.rs"), said(81)]);
        ticked(&mut rt, |s| last(s) == 81);
        frames(&mut rt);
        let open = ["command-10", "command-78", "command-80"].map(|key| expanded(&rt, key));
        assert_eq!(open, [Some(true), Some(true), Some(false)]);
        assert!(shows(&rt, "first.rs") && shows(&rt, "second.rs") && !shows(&rt, "third.rs"));
        assert_eq!(
            inside(&rt, "event-81"),
            !higher,
            "the end is followed only from the end"
        );
        if higher {
            assert!(inside(&rt, "command-10"));
            assert_eq!(rect(&rt, "command-10"), before);
        }
    }
}
