//! Parts that share rows draw the groups of those rows, and a failed one its error.

use super::*;

/// The rows and figures of `yard/src/pages/shared_tests.rs`.
const SHARED: &str = r#"{"v":1,"title":"Shared","filled_at":1,
"data":{"runs":{"columns":["day","model","usd"],"rows":[["Mon","B",2],["Sun",null,0],["Mon","A",1],["Tue","B",null],["Tue","C",3],[null,"A",2]]}},
"parts":[PART]}"#;

#[test]
fn every_shared_part_draws_its_groups_or_its_error_at_both_sizes() {
    let columns = r#""columns":[{"id":"model","title":"Model"},{"id":"usd","title":"Spend","kind":"number","format":"money"}]"#;
    let by = r#""id":"c","of":"runs","by":"day","sum":"usd","format":"money""#;
    for (part, expected) in [
        (
            format!(r#"{{"type":"bar_chart",{by}}}"#),
            &["Mon", "Sun", "Tue", "$3.00", "$0.00"][..],
        ),
        (
            format!(r#"{{"type":"bar_chart","split":"model",{by}}}"#),
            &["Mon", "Tue", "$2.00", "$1.00", "$3.00"],
        ),
        (
            format!(r#"{{"type":"line_chart",{by}}}"#),
            &["Mon: usd $3.00", "Sun: usd $0.00", "Tue: usd $3.00"],
        ),
        (
            format!(r#"{{"type":"line_chart","split":"model",{by}}}"#),
            &["Mon: B $2.00", "A $1.00", "C $3.00"],
        ),
        (
            r#"{"type":"donut_chart","id":"d","of":"runs","by":"model","sum":"usd"}"#.into(),
            &["A: 3 (37.5%); C: 3 (37.5%); B: 2 (25%)"],
        ),
        (
            format!(r#"{{"type":"table","id":"t","of":"runs","by":"model",{columns}}}"#),
            &["Model\nSpend\nA\n$3.00\nC\n$3.00\nB\n$2.00"],
        ),
        (
            format!(r#"{{"type":"table","id":"t","of":"runs","filter":false,{columns}}}"#),
            &["$0.00", "$1.00", "$2.00", "$3.00"],
        ),
        (
            r#"{"type":"stats","items":[{"label":"All","value":{"of":"runs","sum":"usd"},"format":"money"}]}"#.into(),
            &["All\n$8.00"],
        ),
        (
            r#"{"type":"bar_chart","id":"e","of":"runs","by":"day","sum":"gone"}"#.into(),
            &["missing column gone"],
        ),
        (
            r#"{"type":"donut_chart","id":"e","of":"lost","by":"day","sum":"usd","error":"no such table: runs"}"#.into(),
            &["no such table: runs"],
        ),
    ] {
        for size in [PHONE, MAC] {
            let rt = drawn(&SHARED.replace("PART", &part), size, false);
            assert_eq!(overflowing(&rt), Vec::<String>::new(), "{size:?} {part}");
            let labels = rt.elements().into_iter().filter_map(|e| e.label);
            let labels: Vec<String> = labels.collect();
            let seen = format!("{}\n{}", texts(&rt), labels.join("\n"));
            for text in expected {
                assert!(seen.contains(text), "{size:?} {part}: no {text:?} in\n{seen}");
            }
        }
    }
}
