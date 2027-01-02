//! Where a job's brief files are read from (`docs/design/repos.md`, "A
//! repo's own briefs"): `[jobs] briefs`, and for a ticket's job in a repo
//! that names one, `[repos."<owner>/<name>"] briefs`, whose files win file
//! by file. Each file is read when it is needed, so an edit reaches the next
//! job without a restart.

use crate::brief::PREAMBLE_HEADING;
use crate::cli::command_forms;
use crate::config::PREAMBLE_MAX_BYTES;
use std::io;
use std::path::{Path, PathBuf};

/// The briefs directories one job reads.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Briefs {
    /// `[jobs] briefs`.
    pub(crate) shared: PathBuf,
    /// The repo's own `briefs`, when it names one.
    pub(crate) own: Option<PathBuf>,
}

impl From<PathBuf> for Briefs {
    fn from(shared: PathBuf) -> Briefs {
        Briefs { shared, own: None }
    }
}

impl Briefs {
    /// `[jobs] briefs` with `own` over it.
    pub(crate) fn new(shared: &Path, own: Option<&Path>) -> Briefs {
        Briefs {
            shared: shared.to_path_buf(),
            own: own.map(Path::to_path_buf),
        }
    }

    /// The path of brief file `name`: the repo's own when that directory
    /// has it, else `[jobs] briefs`'. Only a file certainly absent from the
    /// repo's directory falls through: one there that cannot be read fails
    /// when it is read, naming it.
    pub(crate) fn path(&self, name: &str) -> PathBuf {
        match &self.own {
            Some(own) if own.join(name).try_exists().unwrap_or(true) => own.join(name),
            _ => self.shared.join(name),
        }
    }

    /// Brief file `name`, read now; the error names the path.
    pub(crate) fn read(&self, name: &str) -> Result<String, String> {
        let path = self.path(name);
        std::fs::read_to_string(&path)
            .map_err(|error: io::Error| format!("{}: {error}", path.display()))
    }

    /// Brief file `name` with each `{{key}}` in `values` filled in.
    pub(crate) fn fill(&self, name: &str, values: &[(&str, &str)]) -> Result<String, String> {
        Ok(fill(&self.read(name)?, values))
    }
}

/// The standalone page-writing guide, shipped without adding it to briefs.
#[cfg(test)]
pub const PAGES_GUIDE: &str = include_str!("../briefs/pages.md");
/// The spend dashboard a role publishes, as [`PAGES_GUIDE`] names it.
#[cfg(test)]
pub const SPEND_PAGE: &str = include_str!("../briefs/spend-page.md");

/// The worked cards (`docs/design/console-cards.md`, What roles are told).
/// `yard guide question` prints them; `improve.md` names their path where it
/// says `{{cards}}`.
pub(crate) const CARDS_FILE: &str = "cards.md";
/// The methods `activation.md` names, each read on demand like the cards
/// (`docs/design/roles.md`, section 6). Their sources are in
/// `briefs/methods/`, linked into `briefs/` so that an install, which copies
/// `briefs/*.md` only, holds them beside the other files.
pub(crate) const METHOD_FILES: [&str; 4] = [
    "brainstorming.md",
    "grilling.md",
    "codebase-design.md",
    "splitting-work.md",
];
/// The line on the skills pack, in `activation.md` when `[skills]` is set.
pub(crate) const SKILLS_FILE: &str = "skills.md";
/// The role names part of `activation.md` (console-api.md, Display names):
/// the sentence and its list, in the briefs dir.
pub(crate) const ROLE_NAMES_FILE: &str = "role_names.md";
/// The most bytes the role names part takes of part 1's budget (roles.md,
/// section 6), its sentence and list together.
pub(crate) const ROLE_NAMES_MAX_BYTES: usize = 1000;
/// What a run on a cheaper model is told (roles.md section 10).
pub(crate) const CHEAPER_RUN_FILE: &str = "cheaper-run.md";
/// Added for one in an owner's thread.
pub(crate) const OWNER_THREAD_RUN_FILE: &str = "owner-thread-run.md";
/// What the normal model is told of answers a cheaper one posted.
pub(crate) const THREAD_MOVED_FILE: &str = "thread-moved.md";
/// The line sent with a message such a run is not to act on.
pub(crate) const HAND_OVER_MESSAGE_FILE: &str = "hand-over-message.md";
/// The line sent with a message that changed an owner thread's pick.
pub(crate) const REPICK_MESSAGE_FILE: &str = "repick-message.md";
/// What the run that follows a changed pick is told of those messages.
pub(crate) const REPICKED_FILE: &str = "repicked.md";
/// What a run on a model the owner picked, below the role's own, is told.
pub(crate) const PICKED_RUN_FILE: &str = "picked-model-run.md";
/// The heading of what a run is told of the one that handed to it.
pub(crate) const HANDED_UP_FILE: &str = "handed-up.md";
/// What that run left open, at `{{why}}`.
pub(crate) const HANDED_UP_WHY_FILE: &str = "handed-up-why.md";
/// The line before the messages that arrived while it ran.
pub(crate) const HANDED_UP_MESSAGES_FILE: &str = "handed-up-messages.md";
/// Names the owner's posts among them, which are given as their own messages.
pub(crate) const HANDED_UP_OWNER_FILE: &str = "handed-up-owner.md";

/// Brief file `name` of `[jobs] briefs` (`dir`), which activations read.
pub(crate) fn shared(dir: &Path, name: &str) -> Result<String, String> {
    let path = dir.join(name);
    std::fs::read_to_string(&path).map_err(|error| format!("{}: {error}", path.display()))
}

/// The longest path the budget of part 1 leaves out: `{{methods}}` is filled
/// with one, and a briefs directory of any length the host allows is valid.
pub const PATH_MAX_BYTES: usize = 4096;

/// `activation.md`, brief part 1, from `[jobs] briefs` (`shared`), with
/// `names` (each role's id and display name, in config order) as its role
/// names part (`role_names.md`, `{{role_names}}`) and the command forms at
/// `{{command_forms}}`, and the directory of the methods at `{{methods}}`,
/// whose length is not counted against the limit. The first [`command_forms::ALWAYS`] forms are always
/// there; the names are cut to the room they leave under
/// [`PREAMBLE_MAX_BYTES`], then further forms are added while they fit.
///
/// `pack` names the skills of the pack, `None` with no `[skills]`: with one,
/// `{{skills}}` is the line of [`SKILLS_FILE`], and a method the pack has too
/// is read from the pack. The skills are not listed.
pub(crate) fn activation_preamble(
    shared: &Path,
    names: &[(&str, &str)],
    pack: Option<&[String]>,
) -> Result<String, String> {
    let template = Briefs::from(shared.to_path_buf()).read(crate::brief::PREAMBLE_FILE)?;
    let lines = command_forms::lines()?;
    let methods = shared.display().to_string();
    let method = |name: &str| match pack.is_some_and(|pack| pack.iter().any(|held| held == name)) {
        true => format!("`yard skill show {name}`"),
        false => format!("`{name}.md`"),
    };
    let (grilling, codebase_design) = (method("grilling"), method("codebase-design"));
    let skills = match pack {
        Some(_) => format!(
            "\n{}\n",
            Briefs::from(shared.to_path_buf()).read(SKILLS_FILE)?.trim()
        ),
        None => String::new(),
    };
    let mut count = command_forms::ALWAYS.min(lines.len());
    let render = |names: &str, count: usize| {
        let forms = lines[..count].join("\n");
        fill(
            &template,
            &[
                ("role_names", names),
                ("command_forms", &forms),
                ("methods", &methods),
                ("grilling", &grilling),
                ("codebase_design", &codebase_design),
                ("skills", &skills),
            ],
        )
    };
    let size = |text: &str| {
        crate::brief::whole(PREAMBLE_HEADING, text, usize::MAX)
            .text
            .len()
    };
    let counted = |text: &str| size(text).saturating_sub(methods.len());
    let room = PREAMBLE_MAX_BYTES.saturating_sub(counted(&render("", count)));
    let names = role_names_part_within(shared, names, room.min(ROLE_NAMES_MAX_BYTES))?;
    while count < lines.len() && counted(&render(&names, count + 1)) <= PREAMBLE_MAX_BYTES {
        count += 1;
    }
    Ok(render(&names, count))
}

/// `improve.md`, the self-improvement run's preamble, filled the same way.
pub(crate) fn improve_preamble(shared: &Path) -> Result<String, String> {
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
pub(crate) fn role_names_part(shared: &Path, names: &[(&str, &str)]) -> Result<String, String> {
    role_names_part_within(shared, names, ROLE_NAMES_MAX_BYTES)
}

fn role_names_part_within(
    shared: &Path,
    names: &[(&str, &str)],
    max: usize,
) -> Result<String, String> {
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
        if part.len() <= max || kept == 0 {
            return Ok(part);
        }
        kept -= 1;
    }
}

/// `preamble` with the role names part after it, so a run whose preamble is
/// not `activation.md` (improve, status) reads the same names as the others
/// (roles.md section 6, part 1a). `preamble` unchanged with no names.
pub(crate) fn with_role_names(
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
pub(crate) fn fill(text: &str, values: &[(&str, &str)]) -> String {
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

    /// A role is sent to a method only if the file is at the path the
    /// preamble gives: each file its lines name ships in the briefs.
    #[test]
    fn every_method_the_activation_preamble_names_is_in_the_briefs() {
        let shipped = Path::new(env!("CARGO_MANIFEST_DIR")).join("briefs");
        let preamble = activation_preamble(&shipped, &[], None).unwrap();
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
        assert!(named.contains(&"brainstorming.md"));
        assert_eq!(named, METHOD_FILES);
        for name in named {
            let text = std::fs::read_to_string(shipped.join(name)).expect(name);
            assert!(text.starts_with("# "), "{name}");
            assert!(crate::cli::doctor::brief_files().contains(&name.to_string()));
        }
    }

    /// With no `[skills]` the brief is what it was before the pack; with
    /// one, a line names the commands and a method the pack has is read there.
    #[test]
    fn the_preamble_names_the_pack_only_when_it_is_set() {
        let shipped = Path::new(env!("CARGO_MANIFEST_DIR")).join("briefs");
        let methods = |pack: Option<&[String]>| {
            let preamble = activation_preamble(&shipped, &[], pack).unwrap();
            let (_, after) = preamble.split_once("Methods, each read").unwrap();
            let (methods, _) = after.split_once("## Posting").unwrap();
            methods.split_once("`:\n").unwrap().1.to_string()
        };
        let brainstorming = "- `brainstorming.md`: the owner asks to brainstorm.\n";
        let grilling = ": the owner wants a plan or idea questioned, or a design has choices \
                        only the owner can make.\n";
        let design = ": you decide where code is split or what an interface looks like.\n";
        let splitting = "- `splitting-work.md`: you turn a plan into two or more tickets.\n\n";
        assert_eq!(
            methods(None),
            format!(
                "{brainstorming}- `grilling.md`{grilling}- `codebase-design.md`{design}{splitting}"
            )
        );
        let line = "When the owner names a skill or a way of working, or you start work a \
                    method may exist for: `yard skill list <words>`, then `yard skill show \
                    <name>`.\n\n";
        assert_eq!(
            methods(Some(&["tables".to_string()])),
            format!(
                "{brainstorming}- `grilling.md`{grilling}- `codebase-design.md`{design}{splitting}{line}"
            )
        );
        let pack = ["codebase-design", "grilling", "splitting-work"].map(str::to_string);
        assert_eq!(
            methods(Some(&pack)),
            format!(
                "{brainstorming}- `yard skill show grilling`{grilling}- `yard skill show codebase-design`\
                 {design}{splitting}{line}"
            )
        );
    }

    fn rendered(heading: &'static str, text: &str) -> usize {
        crate::brief::whole(heading, text, usize::MAX).text.len()
    }

    /// t-2198: the authority file, a charter and the preamble are under
    /// 10,000 characters together. Live charters are not in this repo, so
    /// the authority file and a charter are allowed 6,470 between them.
    #[test]
    fn the_fixed_part_of_a_configured_roles_brief_is_under_10_000_bytes() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"));
        let names = [("coordinator", "Chief"), ("flywheel", "Flywheel")];
        let preamble = activation_preamble(&root.join("briefs"), &names, Some(&[])).unwrap();
        let preamble = rendered(PREAMBLE_HEADING, &preamble);
        const { assert!(PREAMBLE_MAX_BYTES + 6_470 <= 10_000) };
        let starter =
            |file: &str| std::fs::read_to_string(root.join("deploy/starter").join(file)).unwrap();
        let fixed = preamble
            + rendered("Authority", &starter("authority.md"))
            + rendered("Charter", &starter("charter.md"));
        assert!(fixed <= 10_000, "{fixed}");
    }

    /// The activation preamble and its forms stay within their limit, with no
    /// names and with more names than fit, and keep the forms always shown.
    #[test]
    fn the_activation_preamble_fits_its_limit_with_the_forms_always_shown() {
        let shipped = Path::new(env!("CARGO_MANIFEST_DIR")).join("briefs");
        let names = vec![("surveyor", "Signal Box"); 100];
        let lines = command_forms::lines().unwrap();
        for names in [&[][..], &names[..]] {
            let preamble = activation_preamble(&shipped, names, Some(&[])).unwrap();
            let part = crate::brief::whole(PREAMBLE_HEADING, &preamble, usize::MAX);
            let counted = part.text.len() - shipped.display().to_string().len();
            assert!(counted <= PREAMBLE_MAX_BYTES, "{counted}");
            assert!(!preamble.contains("{{"), "{preamble}");
            assert!(preamble.contains("~/clones/<owner>/<name>"));
            assert!(preamble.contains("yard find \"<question>\" --repo <owner/name>"));
            for line in &lines[..command_forms::ALWAYS] {
                assert!(preamble.contains(line), "{line}\n{preamble}");
            }
        }
        assert!(crate::cli::doctor::brief_files().contains(&CARDS_FILE.to_string()));
    }

    /// The brief's opening says the final text is unread, so an owner's post
    /// is answered with a post (roles.md, the `failed` row; t-1203).
    #[test]
    fn the_activation_preamble_says_the_final_text_is_unread() {
        let shipped = Path::new(env!("CARGO_MANIFEST_DIR")).join("briefs");
        let preamble = activation_preamble(&shipped, &[], None).unwrap();
        assert!(
            preamble.contains("nobody reads your final text."),
            "{preamble}"
        );
        assert!(
            preamble.contains("Their post always gets a reply."),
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
        let preamble = activation_preamble(&long, &[], None).unwrap();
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

    #[test]
    fn an_improve_brief_with_six_role_names_fits_the_fixed_budget() {
        let shipped = Path::new(env!("CARGO_MANIFEST_DIR")).join("briefs");
        // Fill the installed cards path without requiring a system-wide install.
        let preamble = fill(
            &shared(&shipped, crate::improve::PREAMBLE_FILE).unwrap(),
            &[("cards", "/usr/local/share/yard/briefs/cards.md")],
        );
        let (store, _) = crate::store::testing::store();
        let names: Vec<_> = (1..=6)
            .map(|n| (format!("role-{n}"), format!("Signal Box {n}")))
            .collect();
        let pairs: Vec<_> = names
            .iter()
            .map(|(id, name)| (id.as_str(), name.as_str()))
            .collect();
        for names in [&[][..], pairs.as_slice()] {
            let preamble = with_role_names(&shipped, names, &preamble).unwrap();
            let built = crate::improve::build(
                &store,
                "role-1",
                &crate::config::Role::default(),
                &preamble,
                "",
                "# Role\n",
            );
            assert!(built.is_ok(), "{} names: {:?}", names.len(), built.err());
        }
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

    #[test]
    fn status_brief_does_not_require_merge_counts_as_news() {
        let shipped = Path::new(env!("CARGO_MANIFEST_DIR")).join("briefs/status.md");
        let text = std::fs::read_to_string(shipped).unwrap();
        assert!(
            !text.contains("use those two figures"),
            "status brief requires the merge counts as before-and-after news"
        );
    }

    #[test]
    fn the_status_and_stand_up_briefs_give_the_four_headings_in_order() {
        let shipped = Path::new(env!("CARGO_MANIFEST_DIR")).join("briefs");
        let headings = [
            "**What changed**",
            "**What's going right**",
            "**What's going wrong**",
            "**What I'm doing next**",
        ];
        for name in ["status.md", "standup.md"] {
            let text = std::fs::read_to_string(shipped.join(name)).unwrap();
            assert!(
                text.contains("A lower or higher merge count is not news by itself"),
                "{name}"
            );
            assert!(
                text.contains(
                    "ready work is waiting to start or finished work is waiting to merge"
                ),
                "{name}"
            );
            assert!(text.contains("say what it waits for"), "{name}");
            assert!(
                text.contains("cause not known") || text.contains("cause is not known"),
                "{name}"
            );
            let mut from = 0;
            for heading in headings {
                let at = text[from..]
                    .find(heading)
                    .unwrap_or_else(|| panic!("{name}: {heading} is missing or out of order"));
                from += at + heading.len();
            }
        }
    }
}
