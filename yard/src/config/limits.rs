//! Compatibility paths for shared limit values; config integration tests stay here.

pub use crate::values::limits::*;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{Config, testing};
    use std::path::Path;

    fn parse(extra: &str) -> Result<Config, String> {
        Config::parse(&(testing::full("yard.db") + extra), Path::new(""))
            .map_err(|error| error.to_string())
    }

    #[test]
    fn limits_and_stuck_minutes_default_to_todays_values() {
        let config = parse("").unwrap();
        assert_eq!(config.limits.pass_errors, 3);
        assert_eq!(config.limits.no_progress, 3);
        assert_eq!(config.limits.merge_refusals, 5);
        assert_eq!(config.limits.spend_factor, 8);
        assert_eq!(config.stuck_minutes(), 60);
    }

    #[test]
    fn a_limit_is_read_from_the_file_and_held_to_its_bound() {
        let config = parse("\n[limits]\npass_errors = 7\nspend_factor = 2\n").unwrap();
        assert_eq!(config.limits.pass_errors, 7);
        assert_eq!(config.limits.spend_factor, 2);
        assert_eq!(config.limits.no_progress, 3);
        for (name, low, high) in Limits::BOUNDS {
            for value in [low, high] {
                parse(&format!("\n[limits]\n{name} = {value}\n")).unwrap();
            }
            for value in [low - 1, high + 1] {
                let error = parse(&format!("\n[limits]\n{name} = {value}\n")).unwrap_err();
                assert!(
                    error.contains(&format!(
                        "[limits] {name} is {value}: it is {low} to {high}"
                    )),
                    "{error}"
                );
            }
        }
        let error = parse("\n[limits]\nrounds = 3\n").unwrap_err();
        assert!(error.contains("unknown field"), "{error}");
    }
}
