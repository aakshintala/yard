//! The role names part of the fixed part, and the triage list's names
//! (console-api.md, Display names; roles.md section 6).

use std::path::Path;

use super::*;
use crate::store::testing::store;

/// The shipped briefs dir, whose `activation.md` and `role_names.md` the
/// preamble is filled from.
fn shipped() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("briefs")
}

fn config() -> crate::config::Config {
    crate::config::Config::parse(&crate::config::testing::text("yard.db"), Path::new("etc"))
        .unwrap()
}

/// Names the first and third configured role (the second stays unnamed).
fn name_two_of_three(store: &Store, config: &crate::config::Config) -> Vec<(String, String)> {
    let roles = config.role_names();
    assert!(roles.len() >= 3, "{roles:?}");
    store.set_role_name(roles[0], "Signal Box", &roles).unwrap();
    store.set_role_name(roles[2], "Lantern", &roles).unwrap();
    vec![
        (roles[0].to_string(), "Signal Box".to_string()),
        (roles[2].to_string(), "Lantern".to_string()),
    ]
}

/// The shipped preamble filled with `names`, each as an id and its name.
fn preamble_of(names: &[(String, String)]) -> String {
    let pairs: Vec<(&str, &str)> = names
        .iter()
        .map(|(id, name)| (id.as_str(), name.as_str()))
        .collect();
    crate::briefs::activation_preamble(&shipped(), &pairs).unwrap()
}

/// A brief for a note to `ROLE`, built with `preamble`.
fn brief_with_preamble(store: &Store, preamble: &str) -> Brief {
    let post = write(store, PostKind::Post, None, "Look at the board.");
    let subject = Subject::parse(&format!("post:{}", post.id)).unwrap();
    build(
        store,
        ROLE,
        &Role::default(),
        subject,
        preamble,
        AUTHORITY,
        CHARTER,
        &Triage::default(),
    )
    .unwrap()
}

#[test]
fn two_named_roles_and_one_unnamed_give_a_list_of_the_two_in_config_order() {
    let (store, _) = store();
    let config = config();
    let named = name_two_of_three(&store, &config);
    assert_eq!(role_names(&store, &config).unwrap(), named);
    let preamble = preamble_of(&named);
    let list = format!(
        "The owner may write a role by its id or by the name below; commands and `--to` take \
         the id.\n\n- {}: Signal Box\n- {}: Lantern\n",
        named[0].0, named[1].0
    );
    assert!(preamble.contains(&list), "{preamble}");
    assert!(!preamble.contains("{{"), "{preamble}");
}

#[test]
fn no_names_give_no_list_and_no_sentence() {
    let preamble = crate::briefs::activation_preamble(&shipped(), &[]).unwrap();
    assert!(!preamble.contains("## Role names"), "{preamble}");
    assert!(
        !preamble.contains("may write a role by its id"),
        "{preamble}"
    );
    assert!(!preamble.contains("{{role_names}}"), "{preamble}");
    assert!(preamble.contains("## Commands"), "{preamble}");
}

#[test]
fn a_removed_roles_name_is_not_listed_though_the_store_keeps_it() {
    let (store, _) = store();
    let config = config();
    let mut roles = config.role_names();
    roles.push("ghost");
    store.set_role_name("ghost", "Phantom", &roles).unwrap();
    assert_eq!(store.role_names().unwrap()["ghost"], "Phantom");
    let listed = role_names(&store, &config).unwrap();
    assert!(listed.iter().all(|(id, _)| id != "ghost"), "{listed:?}");
}

#[test]
fn two_briefs_of_one_role_with_the_same_names_share_the_fixed_part_and_a_changed_name_shows() {
    let (store, _) = store();
    let config = config();
    let named = name_two_of_three(&store, &config);
    let preamble = preamble_of(&named);
    let first = brief_with_preamble(&store, &preamble);
    let second = brief_with_preamble(&store, &preamble);
    assert_eq!(
        first.framed().split(FIXED_CLOSE).next(),
        second.framed().split(FIXED_CLOSE).next()
    );
    assert_eq!(first.stable_hash(), second.stable_hash());

    store
        .set_role_name(&named[0].0, "Beacon", &config.role_names())
        .unwrap();
    let renamed = role_names(&store, &config).unwrap();
    let preamble = preamble_of(&renamed);
    let third = brief_with_preamble(&store, &preamble);
    assert_ne!(first.stable_hash(), third.stable_hash());
    let fixed = third.framed();
    let fixed = &fixed[..fixed.find(FIXED_CLOSE).unwrap()];
    assert!(
        fixed.contains(&format!("- {}: Beacon\n", named[0].0)),
        "{fixed}"
    );
    assert!(!fixed.contains("Signal Box"), "{fixed}");
}

#[test]
fn a_session_start_carries_the_list_in_its_fixed_part() {
    let (store, _) = store();
    let config = config();
    let named = name_two_of_three(&store, &config);
    let preamble = preamble_of(&named);
    let brief = brief_with_preamble(&store, &preamble);
    let framed = brief.framed();
    let fixed = &framed[..framed.find(FIXED_CLOSE).unwrap()];
    assert!(fixed.contains("## Role names"), "{fixed}");
    assert!(
        fixed.contains(&format!("- {}: Signal Box\n", named[0].0)),
        "{fixed}"
    );
}

#[test]
fn a_list_too_long_for_its_allowance_counts_the_names_left_out() {
    let names: Vec<(String, String)> = (0..60)
        .map(|n| (format!("role-{n:02}"), "Quiet Name".to_string()))
        .collect();
    let pairs: Vec<(&str, &str)> = names
        .iter()
        .map(|(id, name)| (id.as_str(), name.as_str()))
        .collect();
    let part = crate::briefs::role_names_part(&shipped(), &pairs).unwrap();
    assert!(
        part.len() <= crate::briefs::ROLE_NAMES_MAX_BYTES,
        "{}",
        part.len()
    );
    let kept = part.matches("- role-").count();
    assert!(kept > 0 && kept < 60, "{part}");
    assert!(
        part.contains(&format!("{} more names left out.", 60 - kept)),
        "{part}"
    );
}

#[test]
fn the_triage_roles_list_shows_each_name_beside_its_id_within_its_room() {
    let roles = vec![
        RoleLine {
            name: "surveyor".to_string(),
            display: "Signal Box".to_string(),
            charter: "Watches.".to_string(),
            budget: true,
        },
        RoleLine {
            name: "flywheel".to_string(),
            display: String::new(),
            charter: "Lands.".to_string(),
            budget: true,
        },
    ];
    let lines = role_entries(&roles, 4000).unwrap().concat();
    assert!(
        lines.contains("- surveyor (Signal Box): Watches.\n"),
        "{lines}"
    );
    assert!(lines.contains("- flywheel: Lands.\n"), "{lines}");
    // The room the bare lines need, names included: heading, then each
    // line with its two spaces and newline.
    let size =
        "\n### Roles\n".len() + ("- surveyor (Signal Box):".len() + 2) + ("- flywheel:".len() + 2);
    assert!(role_entries(&roles, size).is_ok());
    let error = role_entries(&roles, size - 1).unwrap_err();
    assert!(matches!(error, BriefError::TriageRoles { .. }), "{error}");
}
