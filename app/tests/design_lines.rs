//! The lines the address field shows are the ones the design names for the typed address
//! (`yard/docs/design/app.md`, "1. The app starts"; D-293-1). The lines are read out of the
//! code, so a new one that the design does not name fails here.

const FIELD: &str = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/src/ui/field.rs"));
const ADDRESS: &str = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/src/address.rs"));
const DESIGN: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../yard/docs/design/app.md"
));

/// The text of the string literal that `s` opens with, up to a `{` or the end.
fn literal(s: &str) -> Option<&str> {
    let rest = s.strip_prefix("format!(").unwrap_or(s).strip_prefix('"')?;
    let text = &rest[..rest.find('"')?];
    Some(text.split('{').next().unwrap_or(text))
}

/// Every literal that follows `marker` in `src`.
fn after<'a>(src: &'a str, marker: &str) -> Vec<&'a str> {
    src.match_indices(marker)
        .filter_map(|(i, m)| literal(&src[i + m.len()..]))
        .collect()
}

/// Read a list item and its indented continuation lines, but not its siblings.
fn item_containing<'a>(design: &'a str, marker: &str) -> Option<Vec<&'a str>> {
    let mut lines = design.lines().skip_while(|line| !line.contains(marker));
    let first = lines.next()?;
    let mut item = vec![first];
    item.extend(lines.take_while(|line| line.starts_with("  ") && !line.trim().is_empty()));
    Some(item)
}

#[test]
fn item_reader_excludes_adjacent_items() {
    let design = "- The typed address: first.\n  Second.\n- Another item: wrong.\n  Also wrong.\n";
    assert_eq!(
        item_containing(design, "The typed address:"),
        Some(vec!["- The typed address: first.", "  Second."])
    );
}

#[test]
fn every_line_the_address_field_shows_is_in_the_design() {
    let address = ADDRESS.split("#[cfg(test)]").next().unwrap();
    // Every way the field gets a line is one we read: a new assignment or a new `Err(` that
    // this reader does not understand fails here instead of passing unseen.
    assert_eq!(
        FIELD.matches("error = ").count(),
        FIELD.matches("error = Some(").count() + FIELD.matches("error = None").count(),
        "the field sets its error in a way this test does not read"
    );
    assert_eq!(
        FIELD.matches("error = Some(").count(),
        4,
        "the field sets an error this test does not read; name it in app.md"
    );
    assert_eq!(
        address.matches("Err(").count(),
        3,
        "address.rs has an Err this test does not read"
    );
    let mut lines = after(FIELD, "field.error = Some(");
    lines.extend(after(address, "Err("));
    for want in [
        "Could not reach Yard at ",
        "That address did not answer as Yard",
        "Could not save the address",
        "Type the console's address",
        "The address must start with https",
        "That is not an address",
    ] {
        assert!(
            lines.contains(&want),
            "the code no longer shows {want:?}: {lines:?}"
        );
    }
    assert_eq!(
        lines.len(),
        6,
        "a line was added; name it in app.md: {lines:?}"
    );
    // Only the typed-address item counts, not other text that happens to hold the words.
    let item = item_containing(DESIGN, "The typed address:")
        .expect("app.md has no typed-address item")
        .join(" ");
    for line in lines {
        assert!(
            item.contains(&format!("\"{line}")),
            "the typed-address item in app.md does not name {line:?}"
        );
    }
}
