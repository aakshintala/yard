//! The lines the address field shows are the ones the design names for the typed address
//! (`yard/docs/design/app.md`, "1. The app starts"; D-293-1).

const FIELD: &str = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/src/ui/field.rs"));
const DESIGN: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../yard/docs/design/app.md"
));

#[test]
fn every_line_the_address_field_shows_is_in_the_design() {
    for line in [
        "Could not reach Yard at ",
        "That address did not answer as Yard",
        "Could not save the address",
    ] {
        assert!(FIELD.contains(line), "field.rs no longer shows {line:?}");
        assert!(DESIGN.contains(line), "app.md does not name {line:?}");
    }
}
