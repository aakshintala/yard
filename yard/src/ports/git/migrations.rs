//! Renumbering a branch's migrations after main's (t-542): which entries to
//! rename, to what, and how a reference to one is rewritten. Pure: the live
//! port reads the trees and does the renames.

use super::VersionFormat;

/// The version of a migration entry: its name before the first `_`. An
/// entry with no `_` has none and is never renamed.
pub fn version(name: &str) -> Option<&str> {
    name.split_once('_')
        .map(|(version, _)| version)
        .filter(|version| !version.is_empty())
}

/// The name a reference uses: the entry's name up to its first `.`.
pub fn stem(name: &str) -> &str {
    name.split_once('.').map_or(name, |(stem, _)| stem)
}

/// The renames that put the migrations the branch adds after main's:
/// `(from, to)` in name order. Empty when none of the entries in `head` and
/// not in `main` takes a version main's newest has or sorts after. When one
/// does, every such entry is renamed, keeping their order, to the versions
/// after the newest in `head`, so none takes a version any other has. `Err`
/// says why it cannot be done: a version that does not read as `format`.
pub fn plan(
    main: &[String],
    head: &[String],
    format: VersionFormat,
) -> Result<Vec<(String, String)>, String> {
    let Some(newest_main) = main.iter().filter_map(|name| version(name)).max() else {
        return Ok(Vec::new());
    };
    let mut added: Vec<&String> = head
        .iter()
        .filter(|name| !main.contains(name) && version(name).is_some())
        .collect();
    added.sort();
    if !added
        .iter()
        .any(|name| version(name).is_some_and(|v| v <= newest_main))
    {
        return Ok(Vec::new());
    }
    let newest = head
        .iter()
        .filter_map(|name| version(name))
        .max()
        .unwrap_or(newest_main)
        .max(newest_main);
    let mut at = newest.to_string();
    let mut renames = Vec::new();
    for name in added {
        let old = version(name).unwrap_or_default();
        at = next(&at, format)?;
        renames.push((name.clone(), format!("{at}{}", &name[old.len()..])));
    }
    Ok(renames)
}

/// The version after `version` in `format`: a minute or a second later, or
/// one more at the same width.
pub fn next(version: &str, format: VersionFormat) -> Result<String, String> {
    let bad = || format!("migration version {version} is not {}", name(format));
    if !version.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(bad());
    }
    match format {
        VersionFormat::Number => {
            let number: u64 = version.parse().map_err(|_| bad())?;
            let next = format!("{:0width$}", number + 1, width = version.len());
            match next.len() == version.len() {
                true => Ok(next),
                false => Err(format!(
                    "migration version {version} has no next number of its width"
                )),
            }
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
pub fn replace(text: &str, stems: &[(&str, &str)]) -> (String, Vec<usize>) {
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
        assert!(error.contains("2026 is not YYYYMMDDHHMM"), "{error}");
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
        assert!(next("9999", VersionFormat::Number).is_err());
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
}
