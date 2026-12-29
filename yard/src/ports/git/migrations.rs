//! Renumbering a branch's migrations after main's (t-542): which entries to
//! rename, to what, and how a reference to one is rewritten. Pure: the live
//! port reads the trees and does the renames.

use super::VersionFormat;

/// The version of a migration entry: its name before the first `_`. An
/// entry with no `_` has none and is never renamed.
pub(crate) fn version(name: &str) -> Option<&str> {
    name.split_once('_')
        .map(|(version, _)| version)
        .filter(|version| !version.is_empty())
}

/// The name a reference uses: the entry's name up to its first `.`.
pub(crate) fn stem(name: &str) -> &str {
    name.split_once('.').map_or(name, |(stem, _)| stem)
}

/// The renames that put the migrations the branch adds after main's:
/// `(from, to)` in version order. Empty when none of the entries in `head` and
/// not in `main` takes a version main's newest has or sorts after. When one
/// does, every such entry is renamed, keeping their order, to the versions
/// after the newest in `head`, so none takes a version any other has.
/// Versions compare as numbers, so `9` sorts before `10`. `Err` says why it
/// cannot be done: a version of an added entry that does not read as `format`.
pub(crate) fn plan(
    main: &[String],
    head: &[String],
    format: VersionFormat,
) -> Result<Vec<(String, String)>, String> {
    let mut added: Vec<(u64, &String)> = Vec::new();
    for name in head {
        if main.contains(name) {
            continue;
        }
        if let Some(v) = version(name) {
            added.push((read(v, format)?, name));
        }
    }
    added.sort();
    let newest_of = |names: &[String]| {
        names
            .iter()
            .filter_map(|name| version(name))
            .filter_map(|v| read(v, format).ok().map(|n| (n, v.to_string())))
            .max()
    };
    let Some((newest_main, _)) = newest_of(main) else {
        return Ok(Vec::new());
    };
    if !added.iter().any(|(number, _)| *number <= newest_main) {
        return Ok(Vec::new());
    }
    let mut at = newest_of(head)
        .into_iter()
        .chain(newest_of(main))
        .max()
        .map(|(_, v)| v)
        .unwrap_or_default();
    let mut renames = Vec::new();
    for (_, name) in added {
        let old = version(name).unwrap_or_default();
        at = next(&at, format)?;
        renames.push((name.clone(), format!("{at}{}", &name[old.len()..])));
    }
    Ok(renames)
}

/// The number a version is, when it reads as `format`: digits only, and for
/// a date format the width and a date that exist.
fn read(version: &str, format: VersionFormat) -> Result<u64, String> {
    let bad = || format!("migration version {version} is not {}", name(format));
    if version.is_empty() || version.len() > 18 || !version.bytes().all(|b| b.is_ascii_digit()) {
        return Err(bad());
    }
    if format != VersionFormat::Number {
        next(version, format)?;
    }
    version.parse().map_err(|_| bad())
}

/// The version after `version` in `format`: a minute or a second later, or
/// one more, as wide as the number needs.
pub(crate) fn next(version: &str, format: VersionFormat) -> Result<String, String> {
    let bad = || format!("migration version {version} is not {}", name(format));
    if !version.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(bad());
    }
    match format {
        VersionFormat::Number => {
            let number: u64 = version.parse().map_err(|_| bad())?;
            let next = number.checked_add(1).ok_or_else(bad)?;
            Ok(format!("{next:0width$}", width = version.len()))
        }
        VersionFormat::Minute | VersionFormat::Second => {
            let seconds = format == VersionFormat::Second;
            if version.len() != if seconds { 14 } else { 12 } {
                return Err(bad());
            }
            // Every byte is a digit, so each field reads.
            let field = |at: usize, len: usize| {
                version[at..at + len]
                    .bytes()
                    .fold(0, |n, byte| n * 10 + u32::from(byte - b'0'))
            };
            let (mut year, mut month, mut day) = (field(0, 4), field(4, 2), field(6, 2));
            let (mut hour, mut minute) = (field(8, 2), field(10, 2));
            let mut second = if seconds { field(12, 2) } else { 0 };
            if !(1..=12).contains(&month)
                || day == 0
                || day > days_in(year, month)
                || hour > 23
                || minute > 59
                || second > 59
            {
                return Err(bad());
            }
            // One unit on, carried up through the fields.
            let mut carry = true;
            if seconds {
                second += 1;
                carry = second == 60;
                if carry {
                    second = 0;
                }
            }
            if carry {
                minute += 1;
                carry = minute == 60;
                if carry {
                    minute = 0;
                    hour += 1;
                    carry = hour == 24;
                    if carry {
                        hour = 0;
                        day += 1;
                        if day > days_in(year, month) {
                            day = 1;
                            month += 1;
                            if month == 13 {
                                month = 1;
                                year += 1;
                            }
                        }
                    }
                }
            }
            let mut next = format!("{year:04}{month:02}{day:02}{hour:02}{minute:02}");
            if seconds {
                next.push_str(&format!("{second:02}"));
            }
            match next.len() == version.len() {
                true => Ok(next),
                false => Err(bad()),
            }
        }
    }
}

/// The format as the config writes it.
fn name(format: VersionFormat) -> &'static str {
    match format {
        VersionFormat::Minute => "YYYYMMDDHHMM",
        VersionFormat::Second => "YYYYMMDDHHMMSS",
        VersionFormat::Number => "a number",
    }
}

fn days_in(year: u32, month: u32) -> u32 {
    match month {
        4 | 6 | 9 | 11 => 30,
        2 if year.is_multiple_of(4) && (!year.is_multiple_of(100) || year.is_multiple_of(400)) => {
            29
        }
        2 => 28,
        _ => 31,
    }
}

/// `text` with each `(from, to)` stem replaced where it stands alone: not
/// next to a letter, digit or `_`, so a reference to `1_a` is not found in
/// `1_ab` or `21_a`. The stems that were replaced, by index into `stems`.
pub(crate) fn replace(text: &str, stems: &[(&str, &str)]) -> (String, Vec<usize>) {
    let word = |c: Option<char>| c.is_some_and(|c| c.is_ascii_alphanumeric() || c == '_');
    let mut out = String::with_capacity(text.len());
    let mut used = Vec::new();
    let mut rest = 0;
    let mut at = 0;
    'scan: while at < text.len() {
        if !text.is_char_boundary(at) {
            at += 1;
            continue;
        }
        for (index, (from, to)) in stems.iter().enumerate() {
            if text[at..].starts_with(from)
                && !word(text[..at].chars().next_back())
                && !word(text[at + from.len()..].chars().next())
            {
                out.push_str(&text[rest..at]);
                out.push_str(to);
                at += from.len();
                rest = at;
                if !used.contains(&index) {
                    used.push(index);
                }
                continue 'scan;
            }
        }
        at += 1;
    }
    out.push_str(&text[rest..]);
    (out, used)
}

/// Whether `text` holds one of `versions` standing alone (not next to a
/// letter, digit, `_`, `.`, `-` or `/`), a reference by version that is not
/// a stem. A short number is read as one too: a stale reference is worse than
/// a renumber left to the conflict path.
pub(crate) fn names_version(text: &str, versions: &[&str]) -> bool {
    let word = |c: Option<char>| {
        c.is_some_and(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-' | '/'))
    };
    versions.iter().any(|version| {
        text.match_indices(version).any(|(at, _)| {
            !word(text[..at].chars().next_back())
                && !word(text[at + version.len()..].chars().next())
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(list: &[&str]) -> Vec<String> {
        list.iter().map(|name| name.to_string()).collect()
    }

    #[test]
    fn a_branch_migration_at_or_before_mains_newest_is_renamed_after_it() {
        let main = names(&["0001_a.sql", "202612111000_b.sql", "202612111000_c.sql"]);
        let head = names(&[
            "0001_a.sql",
            "202612111000_b.sql",
            "202612111000_c.sql",
            "202612110900_d.sql",
        ]);
        assert_eq!(
            plan(&main, &head, VersionFormat::Minute).unwrap(),
            [(
                "202612110900_d.sql".to_string(),
                "202612111001_d.sql".to_string()
            )]
        );
        // The same version as main's newest collides too.
        let head = names(&[
            "202612111000_b.sql",
            "202612111000_c.sql",
            "202612111000_e.sql",
        ]);
        assert_eq!(
            plan(&main, &head, VersionFormat::Minute).unwrap(),
            [(
                "202612111000_e.sql".to_string(),
                "202612111001_e.sql".to_string()
            )]
        );
    }

    #[test]
    fn a_branch_migration_after_mains_newest_is_left_alone() {
        let main = names(&["202612111000_b.sql"]);
        let head = names(&["202612111000_b.sql", "202612111001_d.sql"]);
        assert!(
            plan(&main, &head, VersionFormat::Minute)
                .unwrap()
                .is_empty()
        );
        // No migration on main: nothing to sort after.
        assert!(plan(&[], &head, VersionFormat::Minute).unwrap().is_empty());
    }

    #[test]
    fn every_branch_migration_moves_in_order_once_one_collides() {
        let main = names(&["202612111000_b.sql"]);
        let head = names(&["202612111000_b.sql", "202612110900_d.sql", "202612111200_e"]);
        assert_eq!(
            plan(&main, &head, VersionFormat::Minute).unwrap(),
            [
                (
                    "202612110900_d.sql".to_string(),
                    "202612111201_d.sql".to_string()
                ),
                ("202612111200_e".to_string(), "202612111202_e".to_string()),
            ]
        );
    }

    #[test]
    fn a_version_not_in_the_format_is_refused() {
        let main = names(&["2026_b.sql"]);
        let head = names(&["2026_b.sql", "2025_d.sql"]);
        let error = plan(&main, &head, VersionFormat::Minute).unwrap_err();
        assert!(error.contains("2025 is not YYYYMMDDHHMM"), "{error}");
    }

    #[test]
    fn the_next_version_carries_through_the_calendar() {
        let minute = |v: &str| next(v, VersionFormat::Minute).unwrap();
        assert_eq!(minute("202612111000"), "202612111001");
        assert_eq!(minute("202612312359"), "202701010000");
        assert_eq!(minute("202402282359"), "202402290000");
        assert_eq!(minute("202302282359"), "202303010000");
        assert_eq!(
            next("20261231235959", VersionFormat::Second).unwrap(),
            "20270101000000"
        );
        assert_eq!(next("0013", VersionFormat::Number).unwrap(), "0014");
        assert_eq!(next("9999", VersionFormat::Number).unwrap(), "10000");
        assert!(next("202613011000", VersionFormat::Minute).is_err());
    }

    #[test]
    fn a_reference_is_replaced_only_where_it_stands_alone() {
        let stems = [("1000_a", "1001_a")];
        let (text, used) = replace(
            "include_str!(\"migrations/1000_a.sql\"); \"1000_a\" 1000_ab 21000_a",
            &stems,
        );
        assert_eq!(
            text,
            "include_str!(\"migrations/1001_a.sql\"); \"1001_a\" 1000_ab 21000_a"
        );
        assert_eq!(used, [0]);
        assert_eq!(
            replace("nothing — here", &stems),
            ("nothing — here".to_string(), vec![])
        );
    }

    #[test]
    fn an_added_version_not_in_the_format_is_refused_renumber_plan() {
        let main = names(&["202612111100_main.sql"]);
        for bad in [
            "202602300900_bad.sql",
            "202600000000_bad.sql",
            "2026_bad.sql",
        ] {
            let head = names(&["202612111100_main.sql", bad]);
            assert!(plan(&main, &head, VersionFormat::Minute).is_err(), "{bad}");
        }
    }

    #[test]
    fn numbers_compare_by_value_not_by_width() {
        let main = names(&["9_a.sql"]);
        let head = names(&["9_a.sql", "10_b.sql"]);
        assert!(
            plan(&main, &head, VersionFormat::Number)
                .unwrap()
                .is_empty()
        );
        let main = names(&["10_a.sql"]);
        let head = names(&["10_a.sql", "9_b.sql"]);
        assert_eq!(
            plan(&main, &head, VersionFormat::Number).unwrap(),
            [("9_b.sql".to_string(), "11_b.sql".to_string())]
        );
        let main = names(&["9_a.sql"]);
        let head = names(&["9_a.sql", "9_b.sql"]);
        assert_eq!(
            plan(&main, &head, VersionFormat::Number).unwrap(),
            [("9_b.sql".to_string(), "10_b.sql".to_string())]
        );
    }

    #[test]
    fn a_version_alone_is_found_but_a_stem_or_part_of_a_word_is_not() {
        assert!(names_version("applied == 202612110900;", &["202612110900"]));
        assert!(!names_version("202612110900_init", &["202612110900"]));
        assert!(names_version("applied == 9;", &["9"]));
        assert!(!names_version("v1.9 and 19", &["9"]));
    }
}
