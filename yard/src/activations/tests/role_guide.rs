//! The install guide's command for a role's `.activations` folder (t-3525):
//! the folder must be in a group every role account with a runner is in, so
//! that the account can search it and read the activation files below it.

/// The guide's command that makes `.activations` beside a charter in a folder
/// `yard` cannot write gives the folder the group `yard-clients`, the group
/// the role accounts are in, and a mode that lets that group read and search
/// it while other accounts cannot write it.
#[test]
fn the_guide_gives_activations_the_group_role_accounts_are_in() {
    let guide = include_str!("../../../deploy/INSTALL.md");
    let command = guide
        .lines()
        .filter(|line| line.contains("`sudo install -d") && line.contains("/.activations`"))
        .flat_map(|line| line.split('`'))
        .find(|part| part.starts_with("sudo install -d"))
        .expect("the guide's command for a role's .activations folder");
    let words: Vec<&str> = command.split_whitespace().collect();
    let value = |flag: &str| {
        let at = words
            .iter()
            .position(|word| *word == flag)
            .unwrap_or_else(|| panic!("{command}: no {flag}"));
        words[at + 1]
    };
    assert_eq!(value("-g"), "yard-clients", "{command}");
    let mode = u32::from_str_radix(value("-m"), 8).expect("an octal mode");
    assert_eq!(
        mode & 0o050,
        0o050,
        "the group reads and searches: {command}"
    );
    assert_eq!(
        mode & 0o2000,
        0o2000,
        "what is made inside keeps the group: {command}"
    );
    assert_eq!(mode & 0o020, 0, "the group cannot write: {command}");
    assert_eq!(mode & 0o002, 0, "other accounts cannot write: {command}");
}
