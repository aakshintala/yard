//! The one-way keys of `[limits]` (settings.md): a role moves one freely on
//! the safe side of the file's value and never past it; the other side
//! loosens a guard, and that is admin's (or the owner's).

use crate::config::limits::OneWay;
use crate::config::{Config, Limits};

/// Whether `by` may put `value` in `name`: refused, saying why, when `name`
/// is one-way, `by` is a role, and `value` is past the file's value on the
/// side that loosens the guard.
pub(super) fn one_way(
    file: &Config,
    name: &str,
    value: &toml::Value,
    by: &str,
) -> Result<(), String> {
    if crate::store::holds_settings(by) {
        return Ok(());
    }
    let Some((_, way)) = Limits::ONE_WAY.iter().find(|(key, _)| *key == name) else {
        return Ok(());
    };
    let (Some(from_file), Some(n)) = (
        name.strip_prefix("limits.")
            .and_then(|field| file.limits.get(field)),
        value.as_integer(),
    ) else {
        return Ok(());
    };
    let from_file = i64::from(from_file);
    match way {
        OneWay::Lower if n > from_file => Err(format!(
            "{name}: {by} may only lower it from the file's {from_file}; {n} would loosen \
             the guard, which is admin's to do (settings.md)"
        )),
        OneWay::Raise if n < from_file => Err(format!(
            "{name}: {by} may only raise it from the file's {from_file}; {n} would loosen \
             the guard, which is admin's to do (settings.md)"
        )),
        OneWay::Lower | OneWay::Raise => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Key, in_force, set, view};
    use crate::config::{Config, Limits};
    use crate::store::testing::store;
    use crate::store::{ADMIN, SettingEvent, StoreError};
    use std::path::Path;

    /// The example file, with `extra` appended.
    fn file(extra: &str) -> Config {
        let text = crate::config::testing::full("yard.db") + extra;
        Config::parse(&text, Path::new("/srv/yard")).unwrap()
    }

    const CONSOLE: &str = "\n[console]\nlisten = \"127.0.0.1:7878\"\n";

    fn refusal(result: Result<SettingEvent, StoreError>) -> String {
        match result {
            Err(StoreError::SettingRefused(why)) => why,
            other => panic!("not refused: {other:?}"),
        }
    }

    /// The bounds `yard set` holds are the ones a load holds.
    #[test]
    fn a_limits_key_has_the_bound_a_load_holds() {
        let file = file("");
        for (field, low, high) in Limits::BOUNDS {
            let name = format!("limits.{field}");
            let key = Key::of(&file, &name).unwrap();
            assert_eq!(key.bound(), format!("{low} to {high}"), "{name}");
            for value in [low, high] {
                let (store, _) = store();
                set(&file, &store, &name, Some(&value.to_string()), ADMIN, "w")
                    .unwrap_or_else(|error| panic!("{name} = {value}: {error}"));
                let now = in_force(&file, &store).unwrap();
                assert_eq!(now.limits.get(field), Some(value), "{name}");
            }
            for value in [i64::from(low) - 1, i64::from(high) + 1] {
                let (store, _) = store();
                let why = refusal(set(
                    &file,
                    &store,
                    &name,
                    Some(&value.to_string()),
                    ADMIN,
                    "w",
                ));
                assert!(why.contains(&name), "{name} = {value}: {why}");
                assert!(store.settings().unwrap().is_empty());
            }
        }
    }

    /// With no `[limits]` table each key shows today's value, and a set
    /// value is the one in force.
    #[test]
    fn each_limit_is_listed_with_todays_default_and_the_set_value_in_force() {
        let file = file("");
        let (store, _) = store();
        let rows = view(&file, &store).unwrap();
        let value = |rows: &[serde_json::Value], key: &str| {
            rows.iter()
                .find(|row| row["key"] == key)
                .map(|row| (row["value"].clone(), row["file"].clone()))
                .unwrap_or_else(|| panic!("{key} is not listed"))
        };
        for (key, default) in [
            ("limits.pass_errors", "3"),
            ("limits.no_progress", "3"),
            ("limits.merge_refusals", "5"),
            ("limits.spend_factor", "8"),
            ("limits.saved_work_days", "30"),
            ("limits.git_timeout_secs", "600"),
            ("limits.github_timeout_secs", "30"),
        ] {
            assert_eq!(value(&rows, key), (default.into(), default.into()));
        }
        set(
            &file,
            &store,
            "limits.merge_refusals",
            Some("2"),
            "flywheel",
            "w",
        )
        .unwrap();
        let rows = view(&file, &store).unwrap();
        assert_eq!(
            value(&rows, "limits.merge_refusals"),
            ("2".into(), "5".into())
        );
        assert_eq!(in_force(&file, &store).unwrap().limits.merge_refusals, 2);
    }

    /// Each one-way key: a role past the file's value on the loosening side
    /// is refused and writes nothing; admin and the owner are not refused; a
    /// role on the safe side, or at the file's value, is accepted.
    #[test]
    fn a_role_may_only_lower_a_one_way_limit_and_admin_may_raise_it() {
        let file = file(
            "\n[limits]\npass_errors = 4\nno_progress = 4\nmerge_refusals = 4\n\
             spend_factor = 4\n",
        );
        for (name, _) in Limits::ONE_WAY
            .iter()
            .filter(|(_, way)| *way == crate::config::limits::OneWay::Lower)
        {
            let (refused, _) = store();
            let why = refusal(set(&file, &refused, name, Some("5"), "flywheel", "w"));
            assert!(why.contains(name), "{name}: {why}");
            assert!(why.contains("flywheel may only lower it"), "{name}: {why}");
            assert!(why.contains("file's 4"), "{name}: {why}");
            assert!(refused.settings().unwrap().is_empty(), "{name}");

            for by in [ADMIN, crate::store::OWNER] {
                let (store, _) = store();
                set(&file, &store, name, Some("5"), by, "w")
                    .unwrap_or_else(|error| panic!("{name} by {by}: {error}"));
                let field = name.trim_start_matches("limits.");
                assert_eq!(
                    in_force(&file, &store).unwrap().limits.get(field),
                    Some(5),
                    "{name} by {by}"
                );
            }

            for value in ["4", "2"] {
                let (store, _) = store();
                set(&file, &store, name, Some(value), "flywheel", "w")
                    .unwrap_or_else(|error| panic!("{name} = {value}: {error}"));
            }
        }
    }

    /// `limits.saved_work_days` is raise-only: a lower value deletes saved
    /// work sooner, so a role may not go under the file's value, and admin
    /// and the owner may. It is at least 1.
    #[test]
    fn a_role_may_only_raise_saved_work_days_and_admin_may_lower_it() {
        let file = file("\n[limits]\nsaved_work_days = 10\n");
        let name = "limits.saved_work_days";
        let (refused, _) = store();
        let why = refusal(set(&file, &refused, name, Some("5"), "flywheel", "w"));
        assert!(why.contains("flywheel may only raise it"), "{why}");
        assert!(why.contains("file's 10"), "{why}");
        assert!(refused.settings().unwrap().is_empty());
        for by in [ADMIN, crate::store::OWNER] {
            let (store, _) = store();
            set(&file, &store, name, Some("5"), by, "w").unwrap();
            assert_eq!(in_force(&file, &store).unwrap().limits.saved_work_days, 5);
        }
        for value in ["10", "60"] {
            let (store, _) = store();
            set(&file, &store, name, Some(value), "flywheel", "w").unwrap();
        }
        let (store, _) = store();
        let why = refusal(set(&file, &store, name, Some("0"), ADMIN, "w"));
        assert!(why.contains("at least 1"), "{why}");
        // The file's own 0 is refused at load.
        let text = crate::config::testing::full("yard.db") + "\n[limits]\nsaved_work_days = 0\n";
        let error = Config::parse(&text, Path::new("/srv/yard")).unwrap_err();
        assert!(error.to_string().contains("saved_work_days"), "{error}");
    }

    /// A role's value that a later lowering of the file's puts past it is
    /// ignored at start, and the file's value is in force.
    #[test]
    fn a_roles_value_past_a_lowered_file_value_is_not_used() {
        let (store, _) = store();
        let before = file("\n[limits]\npass_errors = 5\n");
        set(
            &before,
            &store,
            "limits.pass_errors",
            Some("4"),
            "flywheel",
            "w",
        )
        .unwrap();
        let after = file("\n[limits]\npass_errors = 2\n");
        let now = super::super::at_start(&after, &store).unwrap();
        assert_eq!(now.limits.pass_errors, 2);
        let row = store.settings().unwrap().pop().unwrap();
        assert!(
            row.ignored
                .as_deref()
                .is_some_and(|why| why.contains("may only lower")),
            "{row:?}"
        );
    }

    /// `console.stuck_minutes`: 60 with no value, at least 5, set only with
    /// a `[console]` table, and either way by a role (settings.md marks it
    /// no one-way key).
    #[test]
    fn stuck_minutes_is_at_least_five_and_set_with_a_console() {
        let none = file("");
        let why = refusal(set(
            &none,
            &store().0,
            "console.stuck_minutes",
            Some("30"),
            ADMIN,
            "w",
        ));
        assert!(why.contains("no [console] table"), "{why}");
        assert_eq!(none.stuck_minutes(), 60);

        let file = file(CONSOLE);
        assert_eq!(file.stuck_minutes(), 60);
        assert_eq!(
            Key::of(&file, "console.stuck_minutes").unwrap().bound(),
            "at least 5"
        );
        for value in ["5", "30", "240"] {
            let (store, _) = store();
            set(
                &file,
                &store,
                "console.stuck_minutes",
                Some(value),
                "flywheel",
                "w",
            )
            .unwrap_or_else(|error| panic!("{value}: {error}"));
            let now = in_force(&file, &store).unwrap();
            assert_eq!(now.stuck_minutes().to_string(), value);
        }
        for value in ["4", "0", "\"60\""] {
            let (store, _) = store();
            let why = refusal(set(
                &file,
                &store,
                "console.stuck_minutes",
                Some(value),
                ADMIN,
                "w",
            ));
            assert!(why.contains("console.stuck_minutes"), "{value}: {why}");
        }
    }
}
