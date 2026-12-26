use super::*;

/// The text `--against` adds for a live file `old` and a new one `new`.
fn shown(old: &str, new: &str) -> String {
    text(&changes(&old.parse().unwrap(), &new.parse().unwrap()))
}

#[test]
fn a_changed_an_added_and_a_removed_key_show_parsed_values() {
    assert_eq!(
        shown(
            "[waits]\nci_minutes = 0x10 # sixteen\ngone = 'a'\n",
            "[waits]\nci_minutes = 45\n[repos.\"o/r\"]\ncheck = [\n  'make', # all\n]\n",
        ),
        "repos.\"o/r\".check\n  old: (not set)\n  new: [\"make\"]\n\
         waits.ci_minutes\n  old: 16\n  new: 45\n\
         waits.gone\n  old: \"a\"\n  new: (not set)"
    );
}

#[test]
fn files_that_read_the_same_show_no_change() {
    assert_eq!(
        shown("a = 16\n[[l]]\nname = 'x'\n", "a=0x10\nl=[{name=\"x\"}]"),
        "no change"
    );
}

#[test]
fn an_added_entry_is_shown_and_the_equal_ones_are_counted() {
    let old = "l = [{ name = 'a' }]";
    assert_eq!(
        shown(old, "l = [{ name = 'b', n = 1 }, { name = 'a' }]"),
        "l\n  added: { n = 1, name = \"b\" }\n  1 unchanged entry not shown",
        "an entry inserted at the top is no change of order"
    );
}

#[test]
fn reordered_entries_are_one_line() {
    assert_eq!(
        shown(
            "l = [{ name = 'a' }, { name = 'b' }]",
            "l = [{ name = 'b' }, { name = 'a' }]",
        ),
        "l\n  order changed\n  2 unchanged entries not shown"
    );
    // A changed entry counts for the order, beside its own line.
    assert_eq!(
        shown(
            "l = [{ name = 'a', n = 1 }, { name = 'b' }]",
            "l = [{ name = 'b' }, { name = 'a', n = 2 }]",
        ),
        "l\n  changed: { n = 1, name = \"a\" } -> { n = 2, name = \"a\" }\n  \
         order changed\n  1 unchanged entry not shown"
    );
}

#[test]
fn an_entry_whose_naming_value_changed_is_removed_and_added() {
    assert_eq!(
        shown("l = [{ name = 'a', n = 1 }]", "l = [{ name = 'b', n = 1 }]"),
        "l\n  removed: { n = 1, name = \"a\" }\n  added: { n = 1, name = \"b\" }"
    );
}

#[test]
fn two_entries_left_with_one_naming_value_are_not_paired() {
    assert_eq!(
        shown(
            "l = [{ job = 'a', n = 1 }, { job = 'a', n = 2 }]",
            "l = [{ job = 'a', n = 3 }]",
        ),
        "l\n  removed: { job = \"a\", n = 1 }\n  removed: { job = \"a\", n = 2 }\n  \
         added: { job = \"a\", n = 3 }"
    );
    // An entry with no naming key is never paired.
    assert_eq!(
        shown("l = [{ n = 1 }]", "l = [{ n = 2 }]"),
        "l\n  removed: { n = 1 }\n  added: { n = 2 }"
    );
}

#[test]
fn a_list_of_tables_one_file_lacks_says_so_and_a_mixed_list_is_whole() {
    assert_eq!(
        shown("", "l = [{ name = 'a' }]"),
        "l\n  old: (not set)\n  added: { name = \"a\" }"
    );
    assert_eq!(
        shown("l = ['m', { model = 'n' }]", "l = [{ model = 'n' }]"),
        "l\n  old: [\"m\", { model = \"n\" }]\n  new: [{ model = \"n\" }]"
    );
}
