//! Where a job's brief files are read from (`docs/design/repos.md`, "A
//! repo's own briefs"): `[jobs] briefs`, and for a ticket's job in a repo
//! that names one, `[repos."<owner>/<name>"] briefs`, whose files win file
//! by file. Each file is read when it is needed, so an edit reaches the next
//! job without a restart.

use std::io;
use std::path::{Path, PathBuf};

/// The briefs directories one job reads.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Briefs {
    /// `[jobs] briefs`.
    pub shared: PathBuf,
    /// The repo's own `briefs`, when it names one.
    pub own: Option<PathBuf>,
}

impl From<PathBuf> for Briefs {
    fn from(shared: PathBuf) -> Briefs {
        Briefs { shared, own: None }
    }
}

impl Briefs {
    /// `[jobs] briefs` with `own` over it.
    pub fn new(shared: &Path, own: Option<&Path>) -> Briefs {
        Briefs {
            shared: shared.to_path_buf(),
            own: own.map(Path::to_path_buf),
        }
    }

    /// The path of brief file `name`: the repo's own when that directory
    /// has it, else `[jobs] briefs`'. Only a file certainly absent from the
    /// repo's directory falls through: one there that cannot be read fails
    /// when it is read, naming it.
    pub fn path(&self, name: &str) -> PathBuf {
        match &self.own {
            Some(own) if own.join(name).try_exists().unwrap_or(true) => own.join(name),
            _ => self.shared.join(name),
        }
    }

    /// Brief file `name`, read now; the error names the path.
    pub fn read(&self, name: &str) -> Result<String, String> {
        let path = self.path(name);
        std::fs::read_to_string(&path)
            .map_err(|error: io::Error| format!("{}: {error}", path.display()))
    }

    /// Brief file `name` with each `{{key}}` in `values` filled in.
    pub fn fill(&self, name: &str, values: &[(&str, &str)]) -> Result<String, String> {
        Ok(fill(&self.read(name)?, values))
    }
}

/// The worked cards (`docs/design/console-cards.md`, What roles are told).
/// No brief adds them: the activation preamble names their path where it
/// says `{{cards}}`, and a role reads them when it writes a card.
pub const CARDS_FILE: &str = "cards.md";
/// The methods `activation.md` names, each read on demand like the cards
/// (`docs/design/roles.md`, section 6). Their sources are in
/// `briefs/methods/`, linked into `briefs/` so that an install, which copies
/// `briefs/*.md` only, holds them beside the other files.
pub const METHOD_FILES: [&str; 3] = ["grilling.md", "codebase-design.md", "splitting-work.md"];
/// The role names part of `activation.md` (console-api.md, Display names):
/// the sentence and its list, in the briefs dir.
pub const ROLE_NAMES_FILE: &str = "role_names.md";
/// The most bytes the role names part takes of part 1's budget (roles.md,
/// section 6), its sentence and list together.
pub const ROLE_NAMES_MAX_BYTES: usize = 1000;
/// What a run on a cheaper model is told (roles.md section 10).
pub const CHEAPER_RUN_FILE: &str = "cheaper-run.md";
/// Added for one in an owner's thread.
pub const OWNER_THREAD_RUN_FILE: &str = "owner-thread-run.md";
/// What the normal model is told of answers a cheaper one posted.
pub const THREAD_MOVED_FILE: &str = "thread-moved.md";
/// The line sent with a message such a run is not to act on.
pub const HAND_OVER_MESSAGE_FILE: &str = "hand-over-message.md";
/// The heading of what a run is told of the one that handed to it.
pub const HANDED_UP_FILE: &str = "handed-up.md";
/// What that run left open, at `{{why}}`.
pub const HANDED_UP_WHY_FILE: &str = "handed-up-why.md";
/// The line before the messages that arrived while it ran.
pub const HANDED_UP_MESSAGES_FILE: &str = "handed-up-messages.md";
/// Names the owner's posts among them, which are given as their own messages.
pub const HANDED_UP_OWNER_FILE: &str = "handed-up-owner.md";

/// Brief file `name` of `[jobs] briefs` (`dir`), which activations read.
pub fn shared(dir: &Path, name: &str) -> Result<String, String> {
    let path = dir.join(name);
    std::fs::read_to_string(&path).map_err(|error| format!("{}: {error}", path.display()))
}

/// The longest path the budget of part 1 leaves out: `{{cards}}` and
/// `{{methods}}` are each filled with one, and a briefs directory of any length the host allows is valid.
pub const PATH_MAX_BYTES: usize = 4096;

/// `activation.md`, brief part 1, from `[jobs] briefs` (`shared`), with
/// `{{cards}}` filled by the path of the worked cards there and `{{methods}}`
/// by the directory of the methods, and with `names` (each role's id and display name, in config
/// order) given as its role names part (`role_names.md`, `{{role_names}}`).
pub fn activation_preamble(shared: &Path, names: &[(&str, &str)]) -> Result<String, String> {
    let cards = shared.join(CARDS_FILE).display().to_string();
    let names = role_names_part(shared, names)?;
    let methods = shared.display().to_string();
    Briefs::from(shared.to_path_buf()).fill(
        crate::brief::PREAMBLE_FILE,
        &[
            ("cards", &cards),
            ("methods", &methods),
            ("role_names", &names),
        ],
    )
}

/// `improve.md`, the self-improvement run's preamble, filled the same way.
pub fn improve_preamble(shared: &Path) -> Result<String, String> {
    preamble(shared, crate::improve::PREAMBLE_FILE)
}

fn preamble(shared: &Path, file: &str) -> Result<String, String> {
    let cards = shared.join(CARDS_FILE).display().to_string();
    Briefs::from(shared.to_path_buf()).fill(file, &[("cards", &cards)])
}

/// The role names part (`role_names.md`) for `names`, with its list of
/// `- <id>: <name>` lines cut to [`ROLE_NAMES_MAX_BYTES`]: the lines that
/// fit, then a line counting the rest. Empty with no names, so the part is
/// left out with its sentence.
pub fn role_names_part(shared: &Path, names: &[(&str, &str)]) -> Result<String, String> {
    if names.is_empty() {
        return Ok(String::new());
    }
    let template = Briefs::from(shared.to_path_buf()).read(ROLE_NAMES_FILE)?;
    let mut kept = names.len();
    loop {
        let mut lines: String = names[..kept]
            .iter()
            .map(|(id, name)| format!("- {id}: {name}\n"))
            .collect();
        if kept < names.len() {
            lines += &format!("{} more names left out.\n", names.len() - kept);
        }
        let part = fill(&template, &[("roles", &lines)]).trim_end().to_string() + "\n\n";
        if part.len() <= ROLE_NAMES_MAX_BYTES || kept == 0 {
            return Ok(part);
        }
        kept -= 1;
    }
}

/// `preamble` with the role names part after it, so a run whose preamble is
/// not `activation.md` (improve, status) reads the same names as the others
/// (roles.md section 6, part 1a). `preamble` unchanged with no names.
pub fn with_role_names(
    shared: &Path,
    names: &[(&str, &str)],
    preamble: &str,
) -> Result<String, String> {
    let part = role_names_part(shared, names)?;
    if part.is_empty() {
        return Ok(preamble.to_string());
    }
    Ok(format!("{}\n\n{part}", preamble.trim_end()))
}

/// `text` with each `{{key}}` of `values` replaced in one pass: a value is
/// never searched for placeholders, so one that quotes `{{key}}` arrives as
/// written. A placeholder not in `values` is left as it is.
pub fn fill(text: &str, values: &[(&str, &str)]) -> String {
    let mut filled = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find("{{") {
        filled.push_str(&rest[..start]);
        rest = &rest[start..];
        let found = values
            .iter()
            .find(|(key, _)| rest[2..].starts_with(key) && rest[2 + key.len()..].starts_with("}}"));
        match found {
            Some((key, value)) => {
                filled.push_str(value);
                rest = &rest[key.len() + 4..];
            }
            None => {
                filled.push_str("{{");
                rest = &rest[2..];
            }
        }
    }
    filled.push_str(rest);
    filled
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::TempDir;

    fn dir(name: &str) -> TempDir {
        TempDir::new("briefs", name)
    }

    #[test]
    fn a_repo_file_wins_file_by_file_and_an_edit_is_read_next_time() {
        let shared = dir("shared");
        let own = dir("own");
        std::fs::write(shared.join("build.md"), "shared build").unwrap();
        std::fs::write(shared.join("fix.md"), "shared fix").unwrap();
        std::fs::write(own.join("build.md"), "own build").unwrap();
        let repo = Briefs::new(&shared, Some(&own));
        let other = Briefs::from(shared.to_path_buf());
        assert_eq!(repo.read("build.md").unwrap(), "own build");
        assert_eq!(repo.read("fix.md").unwrap(), "shared fix");
        assert_eq!(other.read("build.md").unwrap(), "shared build");
        std::fs::write(own.join("build.md"), "own build, edited").unwrap();
        assert_eq!(repo.read("build.md").unwrap(), "own build, edited");
        let error = repo.read("gone.md").unwrap_err();
        assert!(
            error.contains(&shared.join("gone.md").display().to_string()),
            "{error}"
        );
    }

    #[test]
    fn fill_replaces_named_placeholders_once_and_leaves_the_rest() {
        let text = fill("a {{x}} b {{y}} {{z}} {{", &[("x", "{{y}}"), ("y", "2")]);
        assert_eq!(text, "a {{y}} b 2 {{z}} {{");
    }

    /// What roles are told (console-cards.md): the shipped preamble's
    /// section on cards names the worked cards by their path, and fits part
    /// 1's budget with its heading even under a long briefs directory.
    #[test]
    fn the_activation_preamble_says_when_to_use_a_card_and_names_the_worked_cards() {
        let shipped = Path::new(env!("CARGO_MANIFEST_DIR")).join("briefs");
        let root = dir("long");
        let long = root.join("deep/".repeat(30));
        std::fs::create_dir_all(&long).unwrap();
        for name in [crate::brief::PREAMBLE_FILE, CARDS_FILE] {
            std::fs::copy(shipped.join(name), long.join(name)).unwrap();
        }
        let preamble = activation_preamble(&long, &[]).unwrap();
        let path = long.join(CARDS_FILE).display().to_string();
        assert!(path.len() > 150, "{path}");
        let part = crate::brief::whole("How an activation works", &preamble, 0);
        let max = crate::config::PREAMBLE_MAX_BYTES;
        // The path is the only part of the budget that varies with the host.
        let template = std::fs::read_to_string(shipped.join(crate::brief::PREAMBLE_FILE)).unwrap();
        let bare = crate::brief::whole("How an activation works", &template, 0);
        let paths = "{{cards}}".len() + "{{methods}}".len();
        assert!(bare.text.len() - paths <= max, "{}", bare.text.len());
        assert!(part.text.len() <= max + 2 * PATH_MAX_BYTES);
        assert!(!preamble.contains("{{"), "{preamble}");
        let cards = preamble.split("## Cards\n\n").nth(1).unwrap();
        let cards = &cards[..cards.find("\n## ").unwrap()];
        assert!(
            cards.contains(&format!("Three worked cards: `{path}`.")),
            "{cards}"
        );
        for said in [
            "`--card <file>`",
            "several values, a pick plus a reason, a date or a number",
            "options for a few argued choices;",
            "One decision per card",
            "Ask only what you will act on",
            "`says` states what it does",
            "the owner turned down the others: read them before acting",
            "Run `yard card check <file>` before posting",
        ] {
            assert!(cards.contains(said), "{said}\n{cards}");
        }
        // `yard doctor` checks the file is installed with the other briefs.
        assert!(crate::cli::doctor::brief_files().contains(&CARDS_FILE.to_string()));
    }

    /// A role is sent to a method only if the file is at the path the
    /// preamble gives: each file its lines name ships in the briefs.
    #[test]
    fn every_method_the_activation_preamble_names_is_in_the_briefs() {
        let shipped = Path::new(env!("CARGO_MANIFEST_DIR")).join("briefs");
        let preamble = activation_preamble(&shipped, &[]).unwrap();
        let lead = format!(
            "Methods, each read only when you start that work, in `{}`:\n",
            shipped.display()
        );
        let lines = preamble.split_once(&lead).expect("the methods lines").1;
        let named: Vec<&str> = lines
            .lines()
            .take_while(|line| line.starts_with("- `"))
            .map(|line| line.split('`').nth(1).unwrap())
            .collect();
        assert_eq!(named, METHOD_FILES);
        for name in named {
            let text = std::fs::read_to_string(shipped.join(name)).expect(name);
            assert!(text.starts_with("# "), "{name}");
            assert!(crate::cli::doctor::brief_files().contains(&name.to_string()));
        }
    }

    /// The shipped preamble carries console-api.md's paragraph on when a
    /// role posts, word for word (The board, "Who gets a post").
    #[test]
    fn the_activation_preamble_says_to_post_only_when_adding_something() {
        let shipped = Path::new(env!("CARGO_MANIFEST_DIR")).join("briefs");
        let preamble = activation_preamble(&shipped, &[]).unwrap();
        let said = "Post only when you add something. Do not acknowledge, and do not restate \
                    agreement or which side you are on: a post that says only that you agree \
                    is not posted.";
        assert!(preamble.contains(said), "{preamble}");
        assert!(!preamble.contains("--quiet"), "{preamble}");
        // Next to it, the way to end settled with nothing to add: one line,
        // naming `yard activation end` (D-1142-1, D-1156-2).
        let pass = "`yard activation end --settled --why <line>`; the owner's post to you";
        assert!(preamble.contains(pass), "{preamble}");
        assert!(!preamble.contains("yard topic pass"), "{preamble}");
    }

    /// The brief's opening says the final text is unread, so an owner's post
    /// is answered with a post (roles.md, the `failed` row; t-1203).
    #[test]
    fn the_activation_preamble_says_the_final_text_is_unread() {
        let shipped = Path::new(env!("CARGO_MANIFEST_DIR")).join("briefs");
        let preamble = activation_preamble(&shipped, &[]).unwrap();
        let said = "Nobody reads your final text. Anything for the owner or a role is a yard \
                    post.";
        assert!(preamble.contains(said), "{preamble}");
        assert!(
            preamble.contains("; the owner's post to you needs a reply."),
            "{preamble}"
        );
    }

    /// A briefs directory of any length the host allows still builds the
    /// brief: the path in `{{cards}}` is not part of part 1's budget.
    #[test]
    fn a_long_briefs_path_does_not_break_the_activation_brief() {
        let shipped = Path::new(env!("CARGO_MANIFEST_DIR")).join("briefs");
        let root = dir("longbuild");
        let long = root.join("d/".repeat(120));
        std::fs::create_dir_all(&long).unwrap();
        std::fs::copy(shipped.join("activation.md"), long.join("activation.md")).unwrap();
        let preamble = activation_preamble(&long, &[]).unwrap();
        let (store, _) = crate::store::testing::store();
        let new = crate::store::NewPost {
            sender: "surveyor".to_string(),
            addressee: Some("coordinator".to_string()),
            kind: crate::store::PostKind::Post,
            ticket: None,
            reply_to: None,
            body: "Look.".to_string(),
        };
        let post = store.new_post_headed(&new, &[], "Look").unwrap();
        let subject = crate::store::Subject::parse(&format!("post:{}", post.id)).unwrap();
        let built = crate::brief::build(
            &store,
            "coordinator",
            &crate::config::Role::default(),
            subject,
            &preamble,
            "",
            "# Coordinator\n",
            &crate::brief::Triage::default(),
        );
        assert!(built.is_ok(), "{:?}", built.err().map(|e| e.to_string()));
    }

    /// An improve activation's brief carries the Cards section with the
    /// worked cards' path, within the part-1 budget.
    #[test]
    fn an_improve_activations_brief_contains_the_cards_section() {
        let shipped = Path::new(env!("CARGO_MANIFEST_DIR")).join("briefs");
        let root = dir("improve");
        for name in [crate::improve::PREAMBLE_FILE, CARDS_FILE] {
            std::fs::copy(shipped.join(name), root.join(name)).unwrap();
        }
        let preamble = improve_preamble(&root).unwrap();
        assert!(!preamble.contains("{{"), "{preamble}");
        let (store, _) = crate::store::testing::store();
        let built = crate::improve::build(
            &store,
            "flywheel",
            &crate::config::Role::default(),
            &preamble,
            "",
            "# Flywheel\n",
        )
        .unwrap();
        let text = built.text();
        let part = crate::brief::whole("x", &preamble, 0);
        assert!(part.text.len() <= crate::improve::PREAMBLE_MAX_BYTES);
        let path = root.join(CARDS_FILE).display().to_string();
        assert!(text.contains("## Cards\n"), "{text}");
        assert!(text.contains(&format!("Three worked cards: `{path}`.")));
        assert!(text.contains("Run `yard card check <file>` before posting"));
    }
}
