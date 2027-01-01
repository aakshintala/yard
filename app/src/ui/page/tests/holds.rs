//! Bars, slices and rows pressed to hold a value: how a press is made and read out, what the page shows for it
//! and what it leaves alone, and how long it takes.

use serde_json::{Value, json};

use super::*;

/// Each `(day, model, usd)` in turn, and a second set of rows with the same column names.
fn page(rows: &[(&str, &str, f64)], parts: Value) -> String {
    let rows: Vec<Value> = rows.iter().map(|(d, m, n)| json!([d, m, n])).collect();
    json!({"v": 1, "title": "Spend", "filled_at": 1, "parts": parts, "data": {
        "runs": {"columns": ["day", "model", "usd"], "rows": rows},
        "other": {"columns": ["day", "usd"], "rows": [["Wed", 70], ["Thu", 7]]}
    }})
    .to_string()
}

const ROWS: [(&str, &str, f64); 5] = [
    ("Wed", "opus", 1.0),
    ("Wed", "grok", 2.0),
    ("Thu", "opus", 30.0),
    ("Thu", "sol", 4.0),
    ("Fri", "grok", 5.0),
];

fn days(extra: Value) -> Value {
    let mut part = json!({"type": "bar_chart", "id": "days", "label": "By day", "of": "runs",
        "by": "day", "sum": "usd", "format": "money"});
    let more = extra.as_object().unwrap().clone();
    part.as_object_mut().unwrap().extend(more);
    part
}

fn spent(of: &str) -> Value {
    json!({"label": of, "value": {"of": of, "sum": "usd"}, "format": "money"})
}

fn spent_on_other() -> Value {
    json!({"type": "bar_chart", "id": "other", "of": "other", "by": "day", "sum": "usd"})
}

fn models(id: &str) -> Value {
    json!({"type": "table", "id": id, "of": "runs", "by": "model", "search": true, "columns": [
        {"id": "model", "title": "Model"},
        {"id": "usd", "title": "Spend", "kind": "number", "format": "money"}]})
}

fn donut() -> Value {
    json!({"type": "donut_chart", "id": "share", "of": "runs", "by": "model", "sum": "usd",
        "format": "money"})
}

fn held(rt: &Runtime<Shown>, value: &str) -> bool {
    hold_chips(&rt.elements()).iter().any(|v| v == value)
}

/// Whether the button a screen reader calls `name` is pressed.
fn pressed(rt: &Runtime<Shown>, name: &str) -> Option<bool> {
    fn find(node: &Value, name: &str) -> Option<bool> {
        if node["name"] == name && node["role"] == "button" {
            return node["states"]
                .as_array()
                .map(|all| all.contains(&json!("checked")));
        }
        match node {
            Value::Array(all) => all.iter().find_map(|v| find(v, name)),
            Value::Object(all) => all.values().find_map(|v| find(v, name)),
            _ => None,
        }
    }
    let tree = rt.accessibility_json().to_string();
    find(&serde_json::from_str(&tree).unwrap(), name)
}

fn key(rt: &mut Runtime<Shown>, key: Key) {
    let mods = Mods::default();
    rt.key(KeyEvent { key, mods });
    settle(rt);
}

fn shot(rt: &mut Runtime<Shown>, name: &str) {
    if let Some(dir) = crate::shots::dir() {
        let pixels = rt.capture_subtree_pixels("kit-root").unwrap();
        let (w, h, pixels) = pixels.to_rgba().unwrap();
        std::fs::create_dir_all(&dir).unwrap();
        let image = image::RgbaImage::from_raw(w, h, pixels).unwrap();
        image.save(dir.join(format!("{name}.png"))).unwrap();
    }
}

#[test]
fn every_kind_of_mark_is_a_button_for_pointer_and_keyboard() {
    let many: Vec<String> = (0..40).map(|i| format!("day {i}")).collect();
    let mut dense = vec![("Thu", "opus", 34.0)];
    dense.extend(many.iter().map(|day| (day.as_str(), "grok", 12345.0)));
    let stacked = days(json!({"split": "model"}));
    let thu = "Thu: opus $30.00, grok $0.00, sol $4.00";
    for (kind, rows, part, size, mark, name, sum, least) in [
        (
            "single",
            &ROWS[..],
            days(json!({})),
            MAC,
            "mark.1",
            "Thu: $34.00",
            "$34.00",
            28.0,
        ),
        (
            "flat",
            &ROWS,
            days(json!({})),
            PHONE,
            "mark.1",
            "Thu: $34.00",
            "$34.00",
            28.0,
        ),
        (
            "dense",
            &dense,
            days(json!({})),
            MAC,
            "mark.0",
            "Thu: $34",
            "$34.00",
            150.0,
        ),
        (
            "stacked",
            &ROWS,
            stacked.clone(),
            MAC,
            "mark.1",
            thu,
            "$34.00",
            150.0,
        ),
        (
            "stacked flat",
            &ROWS,
            stacked.clone(),
            PHONE,
            "mark.1",
            thu,
            "$34.00",
            28.0,
        ),
        (
            "legend",
            &ROWS,
            stacked,
            MAC,
            "entry.1",
            "grok: $7.00",
            "$7.00",
            28.0,
        ),
        (
            "slice",
            &ROWS,
            donut(),
            MAC,
            "mark.1",
            "grok: $7.00 (16.67%)",
            "$7.00",
            28.0,
        ),
        (
            "slice's legend line",
            &ROWS,
            donut(),
            MAC,
            "entry.1",
            "grok: $7.00 (16.67%)",
            "$7.00",
            28.0,
        ),
        (
            "slice's legend line on a phone",
            &ROWS,
            donut(),
            PHONE,
            "entry.1",
            "grok: $7.00 (16.67%)",
            "$7.00",
            44.0,
        ),
        (
            "row",
            &ROWS,
            models("m"),
            MAC,
            "row.1",
            "grok: Spend $7.00",
            "$7.00",
            28.0,
        ),
        (
            "row on a phone",
            &ROWS,
            models("m"),
            PHONE,
            "row.1",
            "grok: Spend $7.00",
            "$7.00",
            44.0,
        ),
    ] {
        let parts = json!([part, {"type": "stats", "items": [spent("runs")]}]);
        let mut rt = drawn(&page(rows, parts), size, false);
        let mark = format!("page.0.{mark}");
        let before = keyed(&rt, &mark).unwrap().rect;
        assert!(before[3] >= least, "{kind}: {before:?}");
        assert!(
            !has(&rt, sum) || ["single", "flat", "row", "row on a phone"].contains(&kind),
            "{kind}"
        );
        assert_eq!(pressed(&rt, name), Some(false), "{kind}");

        tap(&mut rt, &mark);
        assert_eq!(pressed(&rt, name), Some(true), "{kind}");
        assert!(has(&rt, sum), "{kind}: {}", texts(&rt));
        assert_eq!(
            keyed(&rt, &mark).unwrap().rect,
            before,
            "{kind} stays in place"
        );
        assert_eq!(overflowing(&rt), Vec::<String>::new(), "{kind}");
        tap(&mut rt, &mark);
        assert_eq!(pressed(&rt, name), Some(false), "{kind}");

        let focused = |rt: &Runtime<Shown>| keyed(rt, &mark).unwrap().focused;
        for _ in 0..60 {
            if focused(&rt) {
                break;
            }
            key(&mut rt, Key::Tab);
        }
        assert!(focused(&rt), "Tab reaches {kind}");
        key(&mut rt, Key::Text(" ".into()));
        assert_eq!(pressed(&rt, name), Some(true), "Space on {kind}");
        key(&mut rt, Key::Enter);
        assert_eq!(pressed(&rt, name), Some(false), "Enter on {kind}");
    }
}

/// The slices' boxes lie over each other: opus takes the ring from the top round to the left.
#[test]
fn a_pointer_holds_the_slice_under_it_and_nothing_beside_the_ring() {
    let mut rt = drawn(&page(&ROWS, json!([donut()])), MAC, false);
    // Opus is the largest, so its box is the whole chart.
    let [x, y, w, h] = keyed(&rt, "page.0.mark.0").unwrap().rect;
    for (across, down, value) in [
        (0.5, 0.5, None),
        (0.03, 0.03, None),
        (0.88, 0.5, Some("opus")),
        (0.2, 0.3, Some("grok")),
        (0.5, 0.88, Some("opus")),
        (0.42, 0.13, Some("sol")),
    ] {
        let (x, y) = (x + w * across, y + h * down);
        rt.pointer_move(x, y);
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        settle(&mut rt);
        let chips = hold_chips(&rt.elements());
        let expected: Vec<&str> = value.into_iter().collect();
        assert_eq!(chips, expected, "at {across}, {down}");
    }
}

#[test]
fn a_donut_with_nothing_spent_keeps_its_legend_to_press() {
    let rows = [
        ("Wed", "opus", 1.0),
        ("Thu", "opus", 0.0),
        ("Thu", "sol", 0.0),
    ];
    let mut rt = drawn(&page(&rows, json!([days(json!({})), donut()])), MAC, false);
    tap(&mut rt, "page.0.mark.1");
    assert!(held(&rt, "Thu") && has(&rt, "No figures"));
    assert!(keyed(&rt, "page.1.mark.0").is_none(), "no ring to press");
    assert_eq!(pressed(&rt, "sol: $0.00 (0%)"), Some(false));
    tap(&mut rt, "page.1.entry.1");
    assert!(held(&rt, "Thu") && held(&rt, "sol"));
    assert_eq!(pressed(&rt, "sol: $0.00 (0%)"), Some(true));
}

#[test]
fn holds_combine_move_and_clear_and_new_figures_keep_those_still_in_the_rows() {
    let all = json!({"type": "table", "id": "all", "of": "runs", "filter": false, "columns": [
        {"id": "usd", "title": "Every run", "kind": "number", "format": "money"}]});
    let out = json!({"type": "bar_chart", "id": "out", "of": "runs", "by": "day", "sum": "usd",
        "filter": false});
    let (mut kept_donut, mut kept_rows) = (donut(), models("kept"));
    kept_donut["filter"] = json!(false);
    kept_rows["filter"] = json!(false);
    let parts = json!([
        days(json!({"split": "model"})),
        {"type": "stats", "items": [spent("runs"), spent("other")]},
        models("models"), all, out, kept_donut, kept_rows
    ]);
    let mut rt = drawn(&page(&ROWS, parts.clone()), MAC, false);
    assert!(has(&rt, "Press a bar or a row to filter"));
    assert!(has(&rt, "$42.00") && has(&rt, "$77.00"));
    assert!(keyed(&rt, "page.4.mark.0").is_none(), "opted out");
    assert!(keyed(&rt, "page.5.entry.0").is_none(), "opted out");
    assert_eq!(pressed(&rt, "opus: Spend $31.00"), Some(false));
    let line = keyed(&rt, "page.holds").unwrap().rect;

    tap(&mut rt, "page.0.mark.1");
    tap(&mut rt, "page.0.entry.0");
    // Thursday's opus, in the stat and the table; the other rows and the part kept out stay.
    assert!(held(&rt, "Thu") && held(&rt, "opus") && !has(&rt, "$42.00"));
    assert!(has(&rt, "$30.00") && has(&rt, "$77.00") && has(&rt, "$5.00"));
    assert_eq!(keyed(&rt, "page.holds").unwrap().rect, line);

    tap(&mut rt, "page.0.mark.0");
    assert!(held(&rt, "Wed") && !held(&rt, "Thu"), "a hold moves");
    let mut next = ROWS.to_vec();
    next.retain(|(_, model, _)| *model != "opus");
    let next = check(page(&next, parts).as_bytes()).unwrap();
    rt.update(|s, _| s.page.update(next));
    settle(&mut rt);
    assert!(held(&rt, "Wed") && !held(&rt, "opus"), "{}", texts(&rt));
    assert!(has(&rt, "$2.00"));

    tap(&mut rt, "page.hold.0");
    assert!(has(&rt, "Press a bar or a row to filter") && has(&rt, "$11.00"));
    tap(&mut rt, "page.0.mark.0");
    tap(&mut rt, "page.0.entry.0");
    tap(&mut rt, "page.show-all");
    assert!(has(&rt, "Press a bar or a row to filter") && has(&rt, "$11.00"));
}

#[test]
fn a_press_keeps_a_tables_search_and_sort_and_every_panels_place() {
    let heading = |text: &str| json!({"type": "heading", "text": text});
    let mut sorted = models("d");
    sorted["sort"] = json!(true);
    sorted["columns"][1]["title"] = json!("Cost");
    let parts = json!([
        days(json!({})),
        heading("Models"),
        models("a"),
        heading("Again"),
        models("b"),
        heading("Third"),
        models("c"),
        heading("Fourth"),
        sorted
    ]);
    for (size, name) in [((1018.0, 1400.0), "mac"), (PHONE, "phone")] {
        let mut rt = drawn(&page(&ROWS, parts.clone()), size, false);
        let places = |rt: &Runtime<Shown>| {
            let names = ["Models", "Again", "Third", "Fourth"];
            names.map(|name| top(rt, name)[..2].to_vec())
        };
        type_into(&mut rt, "page.2.search", "opus");
        let mac = name == "mac"; // the phone's last table is below the screen
        if mac {
            rt.click_by_role("columnheader", "Cost");
            settle(&mut rt);
        }
        // The last table, cheapest first; its rows stand opus first.
        let cheapest_first = |rt: &Runtime<Shown>| {
            let all = rt.elements();
            let last = |text: &str| all.iter().rfind(|e| e.text.as_deref() == Some(text));
            last("sol").unwrap().rect[1] < last("opus").unwrap().rect[1]
        };
        assert_eq!(cheapest_first(&rt), mac);
        let nothing_held = has(&rt, "Press a bar or a row to filter");
        assert!(nothing_held, "a table's own controls hold nothing");
        let before = places(&rt);
        tap(&mut rt, "page.0.mark.1");
        let table = keyed(&rt, "page.2.table").map(|e| e.rect);
        assert!(has(&rt, "opus"), "{table:?} {}", texts(&rt));
        assert_eq!(
            rt.elements()
                .iter()
                .filter(|e| e.text.as_deref() == Some("sol"))
                .count(),
            3
        );
        assert_eq!(cheapest_first(&rt), mac, "the sort is kept");
        assert_eq!(overflowing(&rt), Vec::<String>::new());
        if mac {
            assert_eq!(places(&rt), before);
        }
        // A row holds its value beside the day, and its own table's search stays.
        tap(&mut rt, "page.2.row.0");
        assert!(held(&rt, "Thu") && held(&rt, "opus"), "{name}");
        assert_eq!(pressed(&rt, "opus: Spend $30.00"), Some(true), "{name}");
        assert!(keyed(&rt, "page.2.row.1").is_none(), "the search is kept");
        assert_eq!(cheapest_first(&rt), mac, "the sort is kept");
        if mac {
            assert_eq!(places(&rt), before);
        }
    }
}

/// Made-up spend, as the owner sees it: pictures for a reader, and the chips and names of each.
#[test]
fn a_held_day_and_model_are_named_over_the_page_and_beside_each_panels_title() {
    let mut rows = Vec::new();
    for (i, day) in [
        "Mon 21", "Tue 22", "Wed 23", "Thu 24", "Fri 25", "Sat 26", "Sun 27",
    ]
    .into_iter()
    .enumerate()
    {
        for (j, model) in ["opus", "sol", "grok"].into_iter().enumerate() {
            rows.push((day, model, ((i * 7 + j * 5) % 11) as f64 * 4.0 + 3.0));
        }
    }
    let parts = json!([
        days(json!({})),
        {"type": "bar_chart", "id": "split", "label": "By day and model", "of": "runs",
            "by": "day", "split": "model", "sum": "usd", "format": "money"},
        {"type": "donut_chart", "id": "share", "label": "Share", "of": "runs", "by": "model",
            "sum": "usd", "format": "money"},
        {"type": "heading", "text": "Models"}, models("models"),
        {"type": "heading", "text": "Runs"},
        {"type": "table", "id": "runs", "of": "runs", "columns": [
            {"id": "day", "title": "Day"}, {"id": "model", "title": "Model"},
            {"id": "usd", "title": "Spend", "kind": "number", "format": "money"}]}
    ]);
    for (size, dark, name) in [
        ((1018.0, 1500.0), false, "light"),
        ((1018.0, 1500.0), true, "dark"),
        ((PHONE.0, 3000.0), false, "phone"),
    ] {
        let mut rt = drawn(&page(&rows, parts.clone()), size, dark);
        shot(&mut rt, &format!("holds-none-{name}"));
        tap(&mut rt, "page.0.mark.3");
        shot(&mut rt, &format!("holds-day-{name}"));
        let named = |rt: &Runtime<Shown>, text: &str| {
            let of = |e: &&ElementInfo| e.text.as_deref() == Some(text);
            rt.elements().iter().filter(of).count()
        };
        // Beside the donut's title and both tables'; the day itself is a mark of the bars.
        let marks = named(&rt, "Thu 24");
        tap(&mut rt, "page.2.entry.1");
        assert_eq!(
            named(&rt, "Thu 24, opus"),
            1,
            "{name}: the rows table leaves both out"
        );
        assert!(held(&rt, "opus"));
        assert!(named(&rt, "Thu 24") < marks);
        assert_eq!(overflowing(&rt), Vec::<String>::new(), "{name}");
        shot(&mut rt, &format!("holds-both-{name}"));
    }
}

/// A post draws its headings apart from what they head, which may have no title of its own.
#[test]
fn a_posts_heading_names_the_holds_of_the_untitled_parts_under_it() {
    let heading = |text: &str| json!({"type": "heading", "text": text});
    let share = json!({"type": "bar_chart", "id": "share", "of": "runs", "by": "model",
        "sum": "usd"});
    let parts = json!([
        days(json!({})),
        heading("Share"),
        share,
        heading("Untouched"),
        spent_on_other(),
        heading("Models"),
        models("a"),
        heading("Again"),
        models("b")
    ]);
    // Wide enough for the two tables to stand side by side, and too narrow.
    for size in [(1018.0, 1600.0), (600.0, 2400.0)] {
        let mut rt = drawn_with_panels(&page(&ROWS, parts.clone()), size, false, false);
        let side_by_side = top(&rt, "Models")[1] == top(&rt, "Again")[1];
        assert_eq!(side_by_side, size.0 > 1000.0);
        tap(&mut rt, "page.0.mark.1");
        let beside = |title: &str| {
            let [x, y, w, h] = top(&rt, title);
            let named = |e: &ElementInfo| {
                let middle = e.rect[1] + e.rect[3] / 2.0;
                let near = e.rect[0] >= x + w && e.rect[0] < x + w + 20.0;
                e.text.as_deref() == Some("Thu") && near && middle > y && middle < y + h
            };
            rt.elements().iter().any(named)
        };
        let titles = ["Share", "Untouched", "Models", "Again"];
        assert_eq!(titles.map(beside), [true, false, true, true], "{size:?}");
    }
}

/// A figure too small to see beside the largest is right; one drawn as long as it is wrong.
#[test]
fn bars_keep_their_lengths_at_the_largest_and_smallest_figures() {
    for (rows, size, side) in [
        ([1e301, 1e302], PHONE, 2),
        ([1e301, 1e302], MAC, 3),
        ([1e-302, 1e-301], PHONE, 2),
    ] {
        let rows = [("a", "opus", rows[0]), ("b", "opus", rows[1])];
        let rt = drawn(&page(&rows, json!([days(json!({}))])), size, false);
        let bar = |i| keyed(&rt, &format!("page.0.bar.{i}")).unwrap().rect[side];
        let (short, long) = (bar(0), bar(1));
        assert!(long > 40.0, "{rows:?} at {size:?}: {long}");
        assert!(
            (long / short - 10.0).abs() < 0.5,
            "{rows:?}: {short} {long}"
        );
        assert_eq!(overflowing(&rt), Vec::<String>::new());
    }
}

/// Run with `--release -- --nocapture` for the time the design aims to keep under 16 ms.
#[test]
fn a_press_on_the_largest_rows_reports_its_time() {
    let names: Vec<(String, String)> = (0..2000)
        .map(|i| (format!("day {}", i % 60), format!("model {}", i % 7)))
        .collect();
    let rows: Vec<_> = names
        .iter()
        .enumerate()
        .map(|(i, (day, model))| (day.as_str(), model.as_str(), i as f64))
        .collect();
    let donut =
        json!({"type": "donut_chart", "id": "donut", "of": "runs", "by": "model", "sum": "usd"});
    let mut parts = vec![days(json!({}))];
    for i in 0..11 {
        let mut part = match i % 4 {
            0 => days(json!({"split": "model"})),
            1 => donut.clone(),
            2 => models("m"),
            _ => json!({"type": "table", "id": "runs", "of": "runs", "columns": [
                {"id": "day", "title": "Day"}, {"id": "model", "title": "Model"},
                {"id": "usd", "title": "Spend", "kind": "number"}]}),
        };
        part["id"] = json!(format!("part{i}"));
        parts.push(part);
    }
    let mut rt = drawn(&page(&rows, json!(parts)), MAC, false);
    let mut times = Vec::new();
    for i in 0..9 {
        let [x, y, w, h] = keyed(&rt, &format!("page.0.mark.{i}")).unwrap().rect;
        let (x, y) = (x + w / 2.0, y + h / 2.0);
        rt.pointer_move(x, y);
        rt.pointer_down(x, y);
        settle(&mut rt);
        let start = std::time::Instant::now();
        rt.pointer_up(x, y);
        let released = start.elapsed();
        rt.frame(1.0 / 60.0);
        times.push((start.elapsed(), released));
        settle(&mut rt);
        assert!(held(&rt, &format!("day {i}")));
    }
    times.sort();
    println!(
        "press to new figures, 2,000 rows and 12 panels: median {:?}, worst {:?}",
        times[4], times[8]
    );
}
