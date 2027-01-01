//! Tests of `[models]`, harnesses and `[roles]`.

use super::*;
use crate::testing::TempDir;

#[test]
fn a_step_loads_as_one_table_a_list_or_a_table_of_the_three_tiers() {
    let body = format!(
        "[models]\n{REVIEWS}\
             diagnose = {{ model = \"model-a\", family = \"family-a\" }}\n\
             questions = [{{ model = \"q1\", family = \"family-a\" }}, \
                          {{ model = \"q2\", family = \"family-c\", provider = \"p2\", \
                            quota_key = \"weekly\" }}]\n\
             fix = {{ model = \"model-a\", family = \"family-a\" }}\n\
             [models.build]\n\
             small = {{ model = \"s\", family = \"family-a\" }}\n\
             normal = [{{ model = \"n1\", family = \"family-a\" }}, {{ model = \"n2\", family = \"family-a\" }}]\n\
             deep = [{{ model = \"d\", family = \"family-a\" }}]\n"
    );
    let config = Config::parse(&with_models(&body), Path::new("")).unwrap();
    let models = &config.models;
    let names = |list: &[Model]| list.iter().map(|m| m.model.clone()).collect::<Vec<_>>();
    // One table is a list of one at every tier.
    for tier in Tier::ALL {
        assert_eq!(names(models.diagnose.get(tier)), ["model-a"]);
        assert_eq!(names(models.questions.get(tier)), ["q1", "q2"]);
    }
    assert_eq!(names(models.build.get(Tier::Small)), ["s"]);
    assert_eq!(names(models.build.get(Tier::Normal)), ["n1", "n2"]);
    assert_eq!(names(models.build.get(Tier::Deep)), ["d"]);
    let first = &models.questions.get(Tier::Normal)[0];
    assert_eq!(
        (first.provider(), first.quota_key.as_deref()),
        ("model:q1".to_string(), None)
    );
    let second = &models.questions.get(Tier::Normal)[1];
    assert_eq!(
        (second.provider(), second.quota_key.as_deref()),
        ("p2".to_string(), Some("weekly"))
    );

    assert_eq!(first.harness, None);

    // `harness` is a name, [a-z][a-z0-9-]*.
    let named = body.replacen(WEEKLY, &format!("{WEEKLY}, harness = \"code-2\""), 1);
    let config = Config::parse(&with_models(&named), Path::new("")).unwrap();
    assert_eq!(
        config.models.questions.get(Tier::Normal)[1]
            .harness
            .as_deref(),
        Some("code-2")
    );
    for bad in ["", "2code", "Code", "code_2", "-code"] {
        let bad = body.replacen(WEEKLY, &format!("{WEEKLY}, harness = {bad:?}"), 1);
        let error = Config::parse(&with_models(&bad), Path::new("")).unwrap_err();
        assert!(error.to_string().contains("[a-z][a-z0-9-]*"), "{error}");
    }

    // An old config's `weight`, which the price list's cost replaced,
    // fails naming the key.
    let weighted = body.replacen(WEEKLY, &format!("{WEEKLY}, weight = 3"), 1);
    let error = Config::parse(&with_models(&weighted), Path::new("")).unwrap_err();
    assert!(
        error.to_string().contains("unknown field `weight`"),
        "{error}"
    );

    // A table missing a tier, an empty list: each fails.
    for bad in [
        body.replacen("deep = [{ model = \"d\", family = \"family-a\" }]\n", "", 1),
        body.replacen(
            "deep = [{ model = \"d\", family = \"family-a\" }]",
            "deep = []",
            1,
        ),
        body.replacen("deep = [", "other = [", 1),
    ] {
        assert!(
            Config::parse(&with_models(&bad), Path::new("")).is_err(),
            "{bad}"
        );
    }
    let error = Config::parse(
        &with_models(&body.replacen("deep = [{ model = \"d\", family = \"family-a\" }]\n", "", 1)),
        Path::new(""),
    )
    .unwrap_err();
    assert!(
        error.to_string().contains("missing field `deep`"),
        "{error}"
    );
}

#[test]
fn a_review_list_with_no_family_outside_the_author_lists_fails() {
    let text = testing::full("yard.db");
    // Every review entry of the build's family.
    let same = text.replacen(
        "[models.review.deep]\nmodel = \"model-b\"\neffort = \"high\"\nfamily = \"family-b\"",
        "[models.review.deep]\nmodel = \"model-b\"\neffort = \"high\"\nfamily = \"family-a\"",
        1,
    );
    let error = Config::parse(&same, Path::new("")).unwrap_err();
    assert!(
        error
            .to_string()
            .contains("review at tier deep has no entry of a family outside"),
        "{error}"
    );
    // A family only a fix list at another tier names counts as an author.
    let body = "[models]\ndiagnose = { model = \"a\", family = \"family-a\" }\n\
             questions = { model = \"a\", family = \"family-a\" }\n\
             build = { model = \"a\", family = \"family-a\" }\n\
             review = [{ model = \"c\", family = \"family-c\" }]\n\
             behaviour = [{ model = \"a\", family = \"family-a\" }, { model = \"b\", family = \"family-b\" }]\n\
             verify = { model = \"b\", family = \"family-b\" }\n\
             [models.fix]\nsmall = { model = \"a\", family = \"family-a\" }\n\
             normal = { model = \"a\", family = \"family-a\" }\n\
             deep = { model = \"c\", family = \"family-c\" }\n";
    let error = Config::parse(&with_models(body), Path::new("")).unwrap_err();
    assert!(
        error.to_string().contains("[models] review at tier small"),
        "{error}"
    );
    // A list with one entry outside them loads.
    let fine = body.replacen(
        "[{ model = \"c\", family = \"family-c\" }]",
        "[{ model = \"c\", family = \"family-c\" }, { model = \"b\", family = \"family-b\" }]",
        1,
    );
    assert!(Config::parse(&with_models(&fine), Path::new("")).is_ok());
}

#[test]
fn a_roles_activation_keys_load_and_a_bad_wake_on_is_refused() {
    let full = testing::full("yard.db");
    let table = "\n[roles.flywheel]\nwake_on = [\"ticket:*:new\", \"ticket:*:parked:ci_failed\", \
                     \"post:alert\"]\nmax_parallel = 3\nactivation_max_minutes = 20\n\
                     attach_stale_secs = 60\n";
    let config = crate::config::testing::parse(&(full.clone() + table), Path::new("")).unwrap();
    let role = config.role("flywheel");
    assert_eq!(role.wake_on.len(), 3);
    assert_eq!(
        (
            role.max_parallel,
            role.activation_max_minutes,
            role.attach_stale_secs
        ),
        (3, 20, 60)
    );
    // No charter or model: the table loads, and starts no activation.
    assert!(config.activating_roles().is_empty());
    assert_eq!(config.park_routing().attach_stale_secs["flywheel"], 60);
    for bad in ["at:2026-12-01T00:00Z", "topic:4:closed", "ticket:*:opened"] {
        let text = format!("{full}\n[roles.flywheel]\nwake_on = [{bad:?}]\n");
        let error = crate::config::testing::parse(&text, Path::new(""))
            .unwrap_err()
            .to_string();
        assert!(error.contains("wake_on") && error.contains(bad), "{error}");
    }
    let error = crate::config::testing::parse(
        &format!("{full}\n[roles.flywheel]\nmax_parallel = 0\n"),
        Path::new(""),
    )
    .unwrap_err()
    .to_string();
    assert!(error.contains("max_parallel"), "{error}");
}

#[test]
fn an_unknown_key_is_an_error_at_any_depth() {
    let full = testing::full("yard.db");
    for (find, replace) in [
        ("database =", "databse = \"x\"\ndatabase ="),
        ("lanes = 2", "lanes = 2\nlane = 3"),
        ("app_id = 1", "app_id = 1\nsecret = \"x\""),
        ("check_tmp =", "check_temp = \"x\"\ncheck_tmp ="),
        ("[models]", "[models]\ncheck = { model = \"m\" }"),
        ("effort = \"high\"", "effrot = \"high\""),
    ] {
        let text = full.replacen(find, replace, 1);
        let error = Config::parse(&text, Path::new("")).unwrap_err();
        assert!(error.to_string().contains("unknown field"), "{error}");
    }
    for (section, key) in [
        ("models", ["summ", "arise"].concat()),
        ("console", ["summary", "reserve", "tokens"].join("_")),
        (
            "console",
            ["max", "summary", "tokens", "per", "day"].join("_"),
        ),
    ] {
        let text = if section == "models" {
            full.replacen("[models]", &format!("[models]\n{key} = 1"), 1)
        } else {
            format!("{full}\n[{section}]\n{key} = 1\n")
        };
        let error = Config::parse(&text, Path::new("")).unwrap_err().to_string();
        assert!(
            error.contains("unknown field") && error.contains(&key),
            "{error}"
        );
    }
}

/// The shipped example serves every model it lists, each by one
/// harness.
#[test]
fn the_example_serves_every_model_it_lists() {
    let config = Config::parse(&testing::full("yard.db"), Path::new("")).unwrap();
    let mut seen = 0;
    for (_, step) in config.models.steps() {
        for entry in Tier::ALL.iter().flat_map(|tier| step.get(*tier)) {
            assert!(
                config.harness_for(&entry.model).is_some(),
                "{}",
                entry.model
            );
            seen += 1;
        }
    }
    assert!(seen > 0);
    let (name, claude) = config.harness_for("claude-opus-5-5").unwrap();
    assert_eq!(name, "claude");
    assert_eq!(claude.program, "claude");
    assert!(claude.carries_env);
    // Its sessions run in a daemon that does not get the job's
    // environment.
    let (name, fiber) = config.harness_for("fiber/provider/model").unwrap();
    assert_eq!(name, "fiber");
    assert!(!fiber.carries_env);
}

#[test]
fn a_model_no_harness_serves_fails_to_load() {
    let text = testing::full("yard.db").replacen(
        "models = [\"claude-\", \"model-a\", \"model-b\"]",
        "models = [\"claude-\", \"model-a\"]",
        1,
    );
    let error = Config::parse(&text, Path::new("")).unwrap_err().to_string();
    assert!(
        error.contains("model \"model-b\" is served by no harness"),
        "{error}"
    );
}

#[test]
fn a_model_two_harnesses_serve_fails_naming_both() {
    let text = testing::full("yard.db").replacen(
        "models = [\"fiber/\"]",
        "models = [\"fiber/\", \"model-\"]",
        1,
    );
    let error = Config::parse(&text, Path::new("")).unwrap_err().to_string();
    assert!(error.contains("model \"model-a\""), "{error}");
    assert!(error.contains("[harness.claude]"), "{error}");
    assert!(error.contains("[harness.fiber]"), "{error}");
}

/// `equal` is of an entry's place on a list: it loads on any entry but a
/// list's first, and a pool row, which has no place, is refused.
#[test]
fn an_equal_mark_loads_after_the_first_entry_and_nowhere_else() {
    let questions = |first: &str, second: &str| {
        with_models(&format!(
            "[models]\n{REVIEWS}\
             diagnose = {{ model = \"model-a\", family = \"family-a\" }}\n\
             build = {{ model = \"model-a\", family = \"family-a\" }}\n\
             fix = {{ model = \"model-a\", family = \"family-a\" }}\n\
             questions = [{{ model = \"q1\", family = \"family-a\"{first} }}, \
                          {{ model = \"q2\", family = \"family-c\"{second} }}]\n"
        ))
    };
    let config = Config::parse(&questions("", ", equal = true"), Path::new("")).unwrap();
    let marks: Vec<bool> = config
        .models
        .questions
        .get(Tier::Normal)
        .iter()
        .map(|entry| entry.equal)
        .collect();
    assert_eq!(marks, [false, true]);

    let error = Config::parse(&questions(", equal = true", ""), Path::new(""))
        .unwrap_err()
        .to_string();
    assert!(
        error.contains("the first entry of a model list, \"q1\", is marked equal"),
        "{error}"
    );
    let pool = "\n[[models.pool]]\nmodel = \"q1\"\nfamily = \"family-a\"\nequal = true\n";
    let error = Config::parse(&(questions("", "") + pool), Path::new(""))
        .unwrap_err()
        .to_string();
    assert!(
        error.contains("[[models.pool]] marks model \"q1\" equal"),
        "{error}"
    );
}

/// A harness is one yard drives: any other name fails the load, and
/// a `via` key is no longer read.
#[test]
fn a_harness_yard_has_no_driver_for_fails_to_load() {
    let full = testing::full("yard.db");
    let other = full + "\n[harness.muse]\nprogram = \"muse\"\nmodels = [\"other-\"]\n";
    let error = Config::parse(&other, Path::new(""))
        .unwrap_err()
        .to_string();
    assert!(
        error.contains("[harness.muse]: yard has no driver for harness"),
        "{error}"
    );
    assert!(
        error.contains("claude, fiber, grok, antigravity, pi"),
        "{error}"
    );
    let via = testing::full("yard.db").replacen(
        "program = \"claude\"",
        "program = \"claude\"\nvia = \"builtin\"",
        1,
    );
    let error = Config::parse(&via, Path::new("")).unwrap_err().to_string();
    assert!(error.contains("unknown field `via`"), "{error}");
    let delegate =
        testing::full("yard.db").replacen("[jobs]", "[jobs]\ndelegate = \"delegate\"", 1);
    let error = Config::parse(&delegate, Path::new(""))
        .unwrap_err()
        .to_string();
    assert!(error.contains("unknown field `delegate`"), "{error}");
}

#[test]
fn antigravity_harness_loads() {
    let config = testing::full("yard.db")
        + "\n[harness.antigravity]\nprogram = \"agy\"\nmodels = [\"gemini-\"]\n";
    Config::parse(&config, Path::new("")).unwrap();
    let pi =
        testing::full("yard.db") + "\n[harness.pi]\nprogram = \"pi\"\nmodels = [\"openai/\"]\n";
    Config::parse(&pi, Path::new("")).unwrap();
    assert_eq!(harness::Driver::named("pi"), Some(harness::Driver::Pi));
    assert_eq!(
        harness::Driver::named("antigravity"),
        Some(harness::Driver::Antigravity)
    );
}

/// Grok Build's harness is `grok`; `cursor`, the name it had, is refused
/// with a message that says so.
#[test]
fn grok_is_taken_and_cursor_is_refused_naming_it() {
    let with = |name: &str| {
        testing::full("yard.db")
            + &format!("\n[harness.{name}]\nprogram = \"grok\"\nmodels = [\"grok-\"]\n")
    };
    Config::parse(&with("grok"), Path::new("")).unwrap();
    let error = Config::parse(&with("cursor"), Path::new(""))
        .unwrap_err()
        .to_string();
    assert!(
        error.contains("[harness.cursor]: yard has no driver for harness \"cursor\": use \"grok\""),
        "{error}"
    );
}

/// `[jobs] path` is required, and nothing falls back to `yardd`'s own
/// `PATH`: a file without it, or with it empty, does not load, and the
/// refusal names the key, the file and this process's `PATH` as a line
/// to copy in (D-268-1).
#[test]
fn a_config_without_jobs_path_is_refused_naming_the_key_the_file_and_this_path() {
    let full = testing::full("yard.db");
    let line = full
        .lines()
        .find(|line| line.starts_with("path = "))
        .unwrap()
        .to_string();
    // hermetic: the refusal names this process's own PATH, and the test compares it.
    let here = std::env::var("PATH").unwrap();
    let copy = path_line(&here);
    for text in [
        full.replacen(&line, "", 1),
        full.replacen(&line, "path = \"\"", 1),
    ] {
        let error = Config::parse(&text, Path::new("")).unwrap_err().to_string();
        assert!(error.contains("[jobs] path is not set"), "{error}");
        assert!(error.contains(&copy), "{error}");
        let dir = crate::testing::temp_path("no-path");
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("yard.toml");
        std::fs::write(&file, &text).unwrap();
        let error = Config::load(&file).unwrap_err().to_string();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(error.contains(&file.display().to_string()), "{error}");
        assert!(error.contains("[jobs] path is not set"), "{error}");
    }
    let config = Config::parse(&full, Path::new("")).unwrap();
    assert_eq!(
        config.jobs.path,
        "/var/lib/yard/.cargo/bin:/usr/local/bin:/usr/sbin:/usr/bin:/bin"
    );
}

#[test]
fn an_idle_window_of_zero_fails() {
    for key in ["idle_secs", "tool_idle_secs"] {
        let text = testing::full("yard.db").replacen("[jobs]", &format!("[jobs]\n{key} = 0"), 1);
        let error = Config::parse(&text, Path::new("")).unwrap_err().to_string();
        assert!(error.contains(&format!("[jobs] {key} is 0")), "{error}");
    }
}

#[test]
fn an_activating_role_with_no_daily_budget_is_warned_about_and_a_long_session_is_not() {
    let full = testing::full("yard.db");
    // No `[roles]` table: surveyor, flywheel and switchyard are long
    // sessions, so nothing is warned about.
    let config = crate::config::testing::parse(&full, Path::new("")).unwrap();
    assert!(config.warnings().is_empty());
    assert!(config.park_routing().unbudgeted.is_empty());
    let tables = "\n[roles]\nstandup_chair = \"reviewer\"\n\n[roles.reviewer]\n\n[roles.builder]\nmax_tokens_per_day = 500000\n\
                      \n[roles.session]\nactivations = false\n";
    let config = crate::config::testing::parse(&(full + tables), Path::new("")).unwrap();
    assert!(config.role("reviewer").activations);
    assert_eq!(config.role("builder").max_tokens_per_day, Some(500_000));
    assert_eq!(config.park_routing().unbudgeted, ["reviewer"]);
    let mut activating = config.park_routing().starting;
    activating.sort();
    assert_eq!(activating, ["builder", "reviewer"]);
    let warnings = config.warnings();
    assert_eq!(warnings.len(), 1);
    assert!(warnings[0].contains("reviewer") && warnings[0].contains("max_tokens_per_day"));
    assert!(
        warnings[0].contains("post to it starts nothing"),
        "{}",
        warnings[0]
    );
}

#[test]
fn a_role_table_sets_its_caps_and_budgets_and_refuses_unknown_keys() {
    let full = testing::full("yard.db");
    let bare = testing::only("yard.db", "flywheel") + "\n[roles.flywheel]\n";
    let config = Config::parse(&bare, Path::new("")).unwrap();
    assert_eq!(config.role("flywheel"), Role::default());
    assert_eq!(Role::default().lessons_always_max_bytes, 8000);
    assert_eq!(Role::default().lessons_matched_max_bytes, 8000);
    let table = "\n[roles.flywheel]\ncommitments_cap = 5\n\
                     lessons_always_max_bytes = 600\nlessons_matched_max_bytes = 700\n";
    let config = crate::config::testing::parse(&(full.clone() + table), Path::new("")).unwrap();
    let role = config.role("flywheel");
    assert_eq!(
        (
            role.commitments_cap,
            role.lessons_always_max_bytes,
            role.lessons_matched_max_bytes
        ),
        (5, 600, 700)
    );
    assert_eq!(config.role("surveyor").commitments_cap, 45);
    assert_eq!(Role::default().commitments_cap, 45);
    let unknown = full + "\n[roles.flywheel]\nlessons_max_bytes = 1\n";
    let error = crate::config::testing::parse(&unknown, Path::new("")).unwrap_err();
    assert!(error.to_string().contains("unknown field"), "{error}");
}

#[test]
fn role_tools_load_and_reject_empty_lists_and_names() {
    let full = testing::full("yard.db");
    let table = |more: &str| format!("{full}\n[roles.flywheel]\n{more}");
    let load = |more: &str| crate::config::testing::parse(&table(more), Path::new(""));
    assert_eq!(load("").unwrap().role("flywheel").tools, None);
    assert_eq!(
        load("tools = [\"Bash\", \"WebFetch\"]")
            .unwrap()
            .role("flywheel")
            .tools,
        Some(vec!["Bash".into(), "WebFetch".into()])
    );
    for value in ["[]", "[\"\"]", "[\"  \"]"] {
        let error = load(&format!("tools = {value}")).unwrap_err().to_string();
        assert!(error.contains("tools"), "{error}");
    }
}

#[test]
fn a_compaction_window_under_what_claude_code_accepts_fails_config_load() {
    let full = testing::full("yard.db");
    let role = Role::default();
    assert_eq!(
        (
            role.compact_window_tokens,
            role.compaction_hooks,
            role.restore_posts_max_bytes
        ),
        (150_000, true, 12_000)
    );
    let table = |more: &str| format!("{full}\n[roles.flywheel]\n{more}");
    let config = crate::config::testing::parse(
        &table("compact_window_tokens = 100000\ncompaction_hooks = false\n"),
        Path::new(""),
    )
    .unwrap();
    let role = config.role("flywheel");
    assert_eq!(
        (role.compact_window_tokens, role.compaction_hooks),
        (100_000, false)
    );
    let error =
        crate::config::testing::parse(&table("compact_window_tokens = 99999\n"), Path::new(""))
            .unwrap_err();
    assert!(
        error.to_string().contains("compact_window_tokens is 99999"),
        "{error}"
    );
}

/// `command_output_max_chars` is unset by default, and when set it must be
/// 4000 to 150000: the range Claude Code's output setting takes.
#[test]
fn a_command_output_cap_is_unset_by_default_and_bounded_when_set() {
    let full = testing::full("yard.db");
    assert_eq!(Role::default().command_output_max_chars, None);
    let table = |more: &str| format!("{full}\n[roles.flywheel]\n{more}");
    let config =
        crate::config::testing::parse(&table("command_output_max_chars = 8000\n"), Path::new(""))
            .unwrap();
    assert_eq!(
        config.role("flywheel").command_output_max_chars,
        Some(8_000)
    );
    for bad in ["3999", "150001"] {
        let error = crate::config::testing::parse(
            &table(&format!("command_output_max_chars = {bad}\n")),
            Path::new(""),
        )
        .unwrap_err();
        assert!(
            error
                .to_string()
                .contains(&format!("command_output_max_chars is {bad}")),
            "{error}"
        );
    }
}

/// `prompt_cache` is `"5m"` or `"1h"`, unset meaning `1h`, on a role with a
/// model on Claude Code; another value, or a role with none, fails the load.
#[test]
fn prompt_cache_takes_five_minutes_or_an_hour_on_a_claude_role() {
    let full = testing::full("yard.db");
    let claude = "model = { model = \"claude-role\", family = \"family-a\" }";
    let table = |more: &str| format!("{full}\n[roles.flywheel]\n{claude}\n{more}");
    let setting = |more: &str| {
        crate::config::testing::parse(&table(more), Path::new(""))
            .unwrap()
            .role("flywheel")
            .prompt_cache_setting()
    };
    assert_eq!(setting(""), "1h");
    assert_eq!(setting("prompt_cache = \"1h\"\n"), "1h");
    assert_eq!(setting("prompt_cache = \"5m\"\n"), "5m");

    let error = crate::config::testing::parse(&table("prompt_cache = \"10m\"\n"), Path::new(""))
        .unwrap_err()
        .to_string();
    assert!(
        error.contains("[roles.flywheel] prompt_cache is \"10m\""),
        "{error}"
    );

    // A role with a Fiber model and one Claude model: the key is accepted,
    // since one entry runs on Claude Code.
    let mixed = format!(
        "{full}\n[roles.flywheel]\nmodel = [{{ model = \"fiber/role-model\", family = \"family-a\" }}, \
         {{ model = \"claude-role\", family = \"family-a\" }}]\nprompt_cache = \"5m\"\n"
    );
    assert_eq!(
        crate::config::testing::parse(&mixed, Path::new(""))
            .unwrap()
            .role("flywheel")
            .prompt_cache_setting(),
        "5m"
    );

    // A role with no model on Claude Code refuses the key, whatever its value.
    for value in ["5m", "1h"] {
        let fiber_only = format!(
            "{full}\n[roles.flywheel]\nmodel = {{ model = \"fiber/role-model\", family = \"family-a\" }}\n\
             prompt_cache = \"{value}\"\n"
        );
        let error = crate::config::testing::parse(&fiber_only, Path::new(""))
            .unwrap_err()
            .to_string();
        assert!(
            error.contains("[roles.flywheel] prompt_cache is set, but no model of its model step runs on Claude Code"),
            "{error}"
        );
    }
    // Without the key, the same Fiber-only role loads.
    let fiber_only = format!(
        "{full}\n[roles.flywheel]\nmodel = {{ model = \"fiber/role-model\", family = \"family-a\" }}\n"
    );
    crate::config::testing::parse(&fiber_only, Path::new("")).unwrap();
}

#[test]
fn a_role_s_model_takes_one_table_a_list_or_a_table_of_tiers() {
    let full = serve_all(&testing::full("yard.db"));
    let names = |config: &Config| {
        let step = config.role("flywheel").model.unwrap();
        Tier::ALL.map(|tier| {
            step.get(tier)
                .iter()
                .map(|m| m.model.clone())
                .collect::<Vec<_>>()
        })
    };
    let one = full.clone()
        + "\n[roles.flywheel]\nmodel = { model = \"role-model\", family = \"family-a\" }\n";
    let config = crate::config::testing::parse(&one, Path::new("")).unwrap();
    assert_eq!(names(&config), [["role-model"]; 3]);
    let list = full.clone()
        + "\n[roles.flywheel]\nmodel = [{ model = \"m1\", family = \"family-a\" }, \
               { model = \"m2\", family = \"family-b\" }]\n";
    let config = crate::config::testing::parse(&list, Path::new("")).unwrap();
    assert_eq!(names(&config), [["m1", "m2"]; 3]);
    let tiers = full.clone()
        + "\n[roles.flywheel.model]\nsmall = { model = \"s\", family = \"family-a\" }\n\
               normal = { model = \"n\", family = \"family-a\" }\n\
               deep = [{ model = \"d\", family = \"family-a\" }]\n";
    let config = crate::config::testing::parse(&tiers, Path::new("")).unwrap();
    assert_eq!(names(&config), [["s"], ["n"], ["d"]]);
    // A tier table missing a tier fails, as it does under `[models]`.
    let missing = tiers.replacen("deep = ", "other = ", 1);
    assert!(crate::config::testing::parse(&missing, Path::new("")).is_err());
    // A role `effort` key fails, naming the model step to put it on.
    let effort = one.clone() + "effort = \"high\"\n";
    let error = crate::config::testing::parse(&effort, Path::new(""))
        .unwrap_err()
        .to_string();
    assert!(
        error.contains("[roles.flywheel] effort") && error.contains("model step"),
        "{error}"
    );
    // No `model`: none.
    let none = full + "\n[roles.flywheel]\ncommitments_cap = 5\n";
    assert!(
        crate::config::testing::parse(&none, Path::new(""))
            .unwrap()
            .role("flywheel")
            .model
            .is_none()
    );
}

#[test]
fn workflows_is_the_one_grant_and_only_may_gives_it() {
    use Grant::*;
    let full = testing::full("yard.db");
    let config = crate::config::testing::parse(&full, Path::new("")).unwrap();
    let grants = |config: &Config, name| -> Option<Vec<Grant>> {
        config
            .grants(name)
            .map(|grants| grants.into_iter().collect())
    };
    assert_eq!(grants(&config, "surveyor"), Some(vec![]));
    assert_eq!(grants(&config, "flywheel"), Some(vec![]));
    assert_eq!(grants(&config, "switchyard"), Some(vec![Workflows]));
    assert_eq!(grants(&config, "coordinator"), None);
    let tables = "\n[roles]\nstandup_chair = \"coordinator\"\n\n[roles.coordinator]\nmay = [\"workflows\"]\n\n\
                      [roles.switchyard]\nmay_not = [\"workflows\"]\n";
    let config = crate::config::testing::parse(&(full.clone() + tables), Path::new("")).unwrap();
    assert_eq!(grants(&config, "coordinator"), Some(vec![Workflows]));
    assert_eq!(grants(&config, "switchyard"), Some(vec![]));
}

#[test]
fn a_removed_or_unknown_grant_fails_the_load_naming_ticket_17() {
    let full = testing::full("yard.db");
    for name in [
        "close",
        "tier",
        "block",
        "run",
        "pause",
        "settle",
        "models",
        "cancel",
        "caps",
        "caps_lower",
        "cache",
    ] {
        for key in ["may", "may_not"] {
            let text = format!("{full}\n[roles.coordinator]\n{key} = [\"{name}\"]\n");
            let error = crate::config::testing::parse(&text, Path::new(""))
                .unwrap_err()
                .to_string();
            assert!(
                error.contains(&format!("grant `{name}` is gone"))
                    && error.contains("identities.md ticket 17"),
                "{key} {name}: {error}"
            );
        }
    }
    for line in [
        "may = [\"merge\"]",
        "may_not = [\"rule\"]",
        "may = [\"Workflows\"]",
    ] {
        let text = format!("{full}\n[roles.coordinator]\n{line}\n");
        let error = crate::config::testing::parse(&text, Path::new(""))
            .unwrap_err()
            .to_string();
        assert!(
            error.contains("unknown grant") && error.contains("ticket 17"),
            "{line}: {error}"
        );
    }
}

#[test]
fn the_roles_are_the_ones_with_a_table_in_file_order() {
    let full = testing::full("yard.db");
    let names = |more: &str| {
        let config = crate::config::testing::parse(&(full.clone() + more), Path::new("")).unwrap();
        config.role_names().join(" ")
    };
    assert_eq!(names(""), "surveyor flywheel switchyard");
    assert_eq!(names("\n[roles]\n"), "surveyor flywheel switchyard");
    assert_eq!(
        names("\n[roles]\nstandup_chair = \"design\"\n\n[roles.design]\n\n[roles.coordinator]\n"),
        "surveyor flywheel switchyard design coordinator"
    );
    assert_eq!(
        names(
            "\n[roles]\nstandup_chair = \"flywheel\"\n\n[roles.flywheel]\n\n[roles.coordinator]\n"
        ),
        "surveyor switchyard flywheel coordinator"
    );
    assert_eq!(
        names(
            "\n[roles]\nstandup_chair = \"coordinator\"\n\n[roles.coordinator]\nmay = [\"workflows\"]\n\n[roles.switchyard]\n"
        ),
        "surveyor flywheel coordinator switchyard"
    );
}

/// t-1088: a harness's cache TTL is its `cache_ttl_minutes`, else claude 60,
/// codex 30 and any other 5 until measured; `[jobs] resume_max_tokens`
/// defaults to 100000. The example sets both to those defaults.
#[test]
fn the_cache_ttl_and_the_resume_limit_default_and_the_example_names_them() {
    let config = Config::load(Path::new("yard.example.toml")).unwrap();
    assert_eq!(config.jobs.resume_max_tokens, 100_000);
    assert_eq!(config.jobs.role_resume_max_tokens, 40_000);
    assert_eq!(config.harness["claude"].cache_ttl_minutes, Some(60));
    let min = |minutes: u64| Duration::from_secs(minutes * 60);
    let mut unset = config.harness["claude"].clone();
    unset.cache_ttl_minutes = None;
    assert_eq!(unset.cache_ttl("claude"), min(60));
    assert_eq!(unset.cache_ttl("fiber"), min(30));
    assert_eq!(unset.cache_ttl("grok"), min(30));
    assert_eq!(unset.cache_ttl("antigravity"), min(5));
    unset.cache_ttl_minutes = Some(7);
    assert_eq!(unset.cache_ttl("fiber"), min(7));

    let text = testing::full("yard.db");
    let omitted: String = text
        .lines()
        .filter(|line| {
            !line.starts_with("resume_max_tokens") && !line.starts_with("role_resume_max_tokens")
        })
        .map(|line| format!("{line}\n"))
        .collect();
    let config = Config::parse(&omitted, Path::new("")).unwrap();
    assert_eq!(config.jobs.resume_max_tokens, 100_000);
    assert_eq!(config.jobs.role_resume_max_tokens, 40_000);
}

/// `[models] review_family` (models.md, section 1): `different` unless the
/// file says `prefer_different`, under which lists of one family load.
#[test]
fn review_family_is_different_unless_the_file_says_prefer_different() {
    let one = "[models]\ndiagnose = { model = \"a\", family = \"family-a\" }\n\
               questions = { model = \"a\", family = \"family-a\" }\n\
               build = { model = \"a\", family = \"family-a\" }\n\
               fix = { model = \"a\", family = \"family-a\" }\n\
               review = { model = \"a\", family = \"family-a\" }\n\
               behaviour = { model = \"a\", family = \"family-a\" }\n\
               verify = { model = \"a\", family = \"family-a\" }\n";
    let load = |value: Option<&str>| {
        let body = match value {
            Some(value) => one.replacen(
                "[models]\n",
                &format!("[models]\nreview_family = {value}\n"),
                1,
            ),
            None => one.to_string(),
        };
        Config::parse(&with_models(&body), Path::new(""))
    };
    for refused in [None, Some("\"different\"")] {
        let error = load(refused).unwrap_err().to_string();
        assert!(
            error.contains("has no entry of a family outside"),
            "{error}"
        );
    }
    let config = load(Some("\"prefer_different\"")).unwrap();
    assert_eq!(config.models.review_family, ReviewFamily::PreferDifferent);
    let text = testing::full("yard.db");
    let config = Config::parse(&text, Path::new("")).unwrap();
    assert_eq!(config.models.review_family, ReviewFamily::Different);
    let error = load(Some("\"any\"")).unwrap_err().to_string();
    assert!(
        error.contains("different") && error.contains("prefer_different"),
        "{error}"
    );
}

#[test]
fn wake_cache_validates_keys_reasons_and_values() {
    let parse = |entry: &str| {
        Config::parse(
            &(testing::full("yard.db") + &format!("\n[roles.surveyor.wake_cache]\n{entry}\n")),
            Path::new(""),
        )
    };
    assert!(parse("post = \"5m\"\ntopic = \"1h\"\npark.questions = \"5m\"").is_ok());
    for bad in [
        "unknown = \"5m\"",
        "park.not_a_reason = \"5m\"",
        "post = \"10m\"",
    ] {
        assert!(parse(bad).is_err(), "{bad}");
    }
}

/// `[roles.<n>.wake_models]` entries are checked as `model` is, and name
/// only wake keys and park reasons.
#[test]
fn a_wake_models_entry_is_refused_where_a_model_would_be() {
    let with = |entry: &str| {
        let text = testing::full("yard.db") + &format!("\n[roles.surveyor.wake_models]\n{entry}\n");
        Config::parse(&text, Path::new(""))
    };
    let model = |name: &str| format!("{{ model = \"{name}\", family = \"family-a\" }}");
    let served = model("model-a");
    for key in [
        "reminder",
        "alert",
        "status",
        "status_prep",
        "post",
        "topic",
        "wake_on",
        "park.job_failed",
    ] {
        with(&format!("{key} = {served}")).unwrap();
        let unserved = with(&format!("{key} = {}", model("nobody-serves-this")))
            .unwrap_err()
            .to_string();
        assert!(
            unserved.contains(&format!("[roles.surveyor] wake_models.{key}"))
                && unserved.contains("is served by no harness"),
            "{unserved}"
        );
    }
    let unknown = with(&format!("standup = {served}")).unwrap_err();
    assert!(unknown.to_string().contains("unknown field"), "{unknown}");
    let reason = with(&format!("park.nonsense = {served}")).unwrap_err();
    assert!(reason.to_string().contains("is no park reason"), "{reason}");
}

/// `account` and `runner` (roles.md section 7): the runner's socket is the
/// account's unless named, and is no setting of its own.
#[test]
fn a_roles_account_names_its_runners_socket() {
    let parse = |keys: &str| {
        let text = testing::full("yard.db") + &format!("\n[roles.keeper]\n{keys}\n");
        Config::parse(&text, Path::new("")).map(|config| config.role("keeper"))
    };
    assert_eq!(parse("").unwrap().runner_socket(), None);
    assert_eq!(
        parse("account = \"yard-keeper\"").unwrap().runner_socket(),
        Some("/run/yard-keeper/runner.sock".into())
    );
    assert_eq!(
        parse("account = \"yard-keeper\"\nrunner = \"/run/other.sock\"")
            .unwrap()
            .runner_socket(),
        Some("/run/other.sock".into())
    );
    for bad in [
        "runner = \"/run/other.sock\"",
        "account = \"\"",
        "account = \"a/b\"",
    ] {
        assert!(parse(bad).is_err(), "{bad}");
    }
}

/// t-2267: `keep_cache_warm_minutes` is off unless set, and takes no 0.
#[test]
fn keep_cache_warm_minutes_is_off_unless_set_and_refuses_zero() {
    let full = testing::full("yard.db");
    let claude = "model = { model = \"claude-role\", family = \"family-a\" }";
    let parse = |more: &str| {
        let text = format!("{full}\n[roles.flywheel]\n{claude}\n{more}");
        crate::config::testing::parse(&text, Path::new(""))
    };
    let setting = |more: &str| {
        parse(more)
            .unwrap()
            .role("flywheel")
            .keep_cache_warm_minutes
    };
    assert_eq!(setting(""), None);
    assert_eq!(setting("keep_cache_warm_minutes = 120\n"), Some(120));
    let error = parse("keep_cache_warm_minutes = 0\n").unwrap_err();
    assert!(
        error.to_string().contains("keep_cache_warm_minutes is 0"),
        "{error}"
    );
}

/// F-9876: a role's account on another host is refused at load when a job
/// could not be sent there by it (contracts.md, "Starting a placed role").
#[test]
fn config_refuses_a_role_machine_that_names_no_usable_account() {
    let base = crate::config::testing::only("yard.db", "flywheel").replace(
        "[hosts.lane-host]",
        "[hosts.remote]\nlanes = 0\nbuilds = 0\n\n[hosts.lane-host]",
    );
    let digest = "a".repeat(64);
    let valid = format!(
        "[roles.flywheel.machines.remote]\n\
         account = \"yard-role-flywheel\"\nuid = 12001\n\
         runner = \"/run/yard-role-flywheel/runner.sock\"\npolicy_digest = \"{digest}\"\n"
    );
    let parse = |mapping: &str| {
        Config::parse(
            &format!("{base}\n[roles.flywheel]\n\n{mapping}"),
            Path::new(""),
        )
    };
    parse(&valid).unwrap();
    let machine = "[roles.flywheel.machines.remote]";
    for (from, to, why) in [
        ("uid = 12001", "uid = 0", "never root's"),
        ("\"/run/yard", "\"run/yard", "runner is the absolute path"),
        (&*digest, &*"a".repeat(63), "64 hex digits"),
        (&*digest, &*"A".repeat(64), "64 hex digits"),
        (&*digest, &*"g".repeat(64), "64 hex digits"),
        (
            machine,
            "[roles.flywheel.machines.unknown]",
            "names no configured host",
        ),
        (
            machine,
            "[roles.flywheel.machines.lane-host]",
            "is [service] host",
        ),
    ] {
        assert_eq!(valid.matches(from).count(), 1, "{from}");
        let refused = parse(&valid.replace(from, to)).unwrap_err();
        assert!(refused.to_string().contains(why), "{to}: {refused}");
    }
}

#[test]
fn config_accepts_local_defaults_and_refuses_unknown_or_remote_hosts() {
    let base = crate::config::testing::only("yard.db", "flywheel");
    for host in [None, Some("lane-host")] {
        let key = host
            .map(|host| format!("host = {host:?}\n"))
            .unwrap_or_default();
        Config::parse(&format!("{base}\n[roles.flywheel]\n{key}"), Path::new("")).unwrap();
    }
    let unknown = Config::parse(
        &format!("{base}\n[roles.flywheel]\nhost = \"unknown\"\n"),
        Path::new(""),
    )
    .unwrap_err();
    assert!(unknown.to_string().contains("names no configured host"));
}

/// role-machines.md section 1: a list yard could not choose from is refused
/// at load, which says what to change.
#[test]
fn a_roles_host_list_and_needs_are_checked_at_load() {
    let base = crate::config::testing::only("yard.db", "flywheel");
    let load = |keys: &str| {
        let text = format!("{base}\n[roles.flywheel]\n{keys}\n");
        Config::parse(&text, Path::new("")).map_err(|error| error.to_string())
    };
    let (own, other) = match crate::config::own_os() {
        "mac" => ("macos", "linux"),
        _ => ("linux", "macos"),
    };
    let listed = load(&format!("hosts = [\"lane-host\"]\nneeds = [{own:?}]")).unwrap();
    let routing = listed.park_routing();
    assert_eq!(routing.role_lists["flywheel"], ["lane-host"]);
    for (keys, why) in [
        ("hosts = []", "hosts is empty"),
        (
            "host = \"lane-host\"\nhosts = [\"lane-host\"]",
            "sets both host and hosts",
        ),
        (
            "hosts = [\"lane-host\", \"lane-host\"]",
            "names \"lane-host\" twice",
        ),
        (
            "hosts = [\"lane-host\", \"unknown\"]",
            "hosts \"unknown\" names no configured host",
        ),
        ("needs = [\"linux\"]", "needs is set without hosts"),
        (
            "hosts = [\"lane-host\"]\nneeds = [\"linux\", \"macos\"]",
            "needs names two systems",
        ),
        ("hosts = [\"lane-host\"]\nneeds = [\"arm64\"]", "arm64"),
        (
            &format!("hosts = [\"lane-host\"]\nneeds = [{other:?}]"),
            "and the role needs",
        ),
    ] {
        let refused = load(keys).unwrap_err();
        assert!(refused.contains(why), "{keys}: {refused}");
    }
}

/// role-machines.md section 1: another machine is taken for a role only with
/// the role's mapping for it, enforcement on and tools that pass on their
/// job's environment. Each refusal says why, at load and at placement.
#[test]
fn a_role_is_placed_on_another_machine_only_with_what_that_needs() {
    let dir = TempDir::new("config", "remote-role");
    let base = crate::config::testing::full("yard.db")
        + &crate::config::testing::authority(&dir)
        + "standup_chair = \"flywheel\"\n";
    let charter = dir.join("charter.md");
    let may_decide = crate::config::testing::MAY_DECIDE;
    std::fs::write(&charter, format!("# Flywheel\n\nLand.\n{may_decide}")).unwrap();
    let role = format!(
        "\n[roles.flywheel]\ncharter = {:?}\nmax_tokens_per_day = 100000000\n\
         model = {{ model = \"model-a\", effort = \"medium\", family = \"family-a\" }}\n\
         \n[hosts.remote]\nlanes = 0\nbuilds = 0\n",
        charter.display().to_string(),
    );
    let mapping = format!(
        "\n[roles.flywheel.machines.remote]\naccount = \"yard-role-flywheel\"\nuid = 12001\n\
         runner = \"/run/yard-role-flywheel/runner.sock\"\npolicy_digest = \"{}\"\n",
        "a".repeat(64)
    );
    let parse = |mapping: &str, enforce, carries: bool| {
        let text = format!("{base}{role}{mapping}");
        let mut config = crate::config::testing::parse(&text, &dir).unwrap();
        config.identity.enforce = enforce;
        config.harness.get_mut("claude").unwrap().carries_env = carries;
        config
    };
    use crate::config::Enforce;
    for (mapping, enforce, carries, reason) in [
        ("", Enforce::On, true, "no account mapping for host remote"),
        (&mapping, Enforce::Warn, true, "identity enforcement is off"),
        (
            &mapping,
            Enforce::On,
            false,
            "does not pass its job's environment",
        ),
    ] {
        let config = parse(mapping, enforce, carries);
        let why = config.remote_role_refusal("flywheel", "remote").unwrap();
        assert!(why.contains(reason), "{why}");
        let routed = config.park_routing().remote_hosts;
        assert_eq!(routed[&("flywheel".into(), "remote".into())], Err(why));
    }
    let config = parse(&mapping, Enforce::On, true);
    assert_eq!(config.remote_role_refusal("flywheel", "remote"), None);
    // Config load refuses a configured host the same way.
    for key in ["host = \"remote\"", "hosts = [\"lane-host\", \"remote\"]"] {
        let text = format!("{base}{role}");
        let text = text.replacen("[hosts.remote]", &format!("{key}\n\n[hosts.remote]"), 1);
        let error = crate::config::testing::parse(&text, &dir).unwrap_err();
        assert!(
            error
                .to_string()
                .contains("[roles.flywheel] role flywheel has no account mapping"),
            "{error}"
        );
    }
}
