//! `yard role charter apply` (`docs/design/roles.md`, section 1): a ratified
//! decision's unified diff applied to a role's charter by the decision's
//! ratifier. The `## May decide` section and the authority file are the
//! owner's, so a diff that touches either is refused.

use std::io::Write;
use std::path::Path;
use std::sync::{Mutex, PoisonError};

use serde_json::json;

use crate::cli::{CliError, Output};
use crate::config::authority::fixed_part_fault;
use crate::config::authority::{MAY_DECIDE, same_file};
use crate::config::{CHARTER_WRAP_BYTES, Config};
use crate::store::major::charter_diff::patch;
use crate::store::{DecisionStanding, PostKind, Store};

/// One apply at a time: each reads the charter, patches it and writes it, so
/// two at once would each patch the same old text and the later write would
/// lose the earlier one's change.
static APPLYING: Mutex<()> = Mutex::new(());

/// Run `f` with no other apply running.
fn serially<T>(f: impl FnOnce() -> T) -> T {
    let _one = APPLYING.lock().unwrap_or_else(PoisonError::into_inner);
    f()
}

fn refuse(why: impl Into<String>) -> CliError {
    CliError::Service(why.into())
}

/// Apply decision `decision`'s diff to `role`'s charter as `by`, and append
/// `charter.changed`. Refused, writing nothing, for any check that fails.
pub(super) fn apply(
    store: &Store,
    config: &Config,
    role: &str,
    decision: i64,
    by: &str,
) -> Result<Output, CliError> {
    let settings = config
        .roles
        .as_ref()
        .and_then(|roles| roles.get(role))
        .ok_or_else(|| refuse(format!("{role} is not a configured role")))?;
    let path = settings
        .charter
        .as_deref()
        .ok_or_else(|| refuse(format!("role {role} has no charter")))?;
    if config.authority.is(path) {
        return Err(refuse(
            "the authority file is changed only by the owner (roles.md section 1)",
        ));
    }
    let post = store.post(decision)?;
    if post.kind != PostKind::Decision {
        return Err(refuse(format!("P-{decision} is not a decision")));
    }
    if matches!(store.decision_standing(&post)?, DecisionStanding::Replaced) {
        let by = store.replaced_by(decision)?;
        return Err(refuse(format!(
            "P-{decision} is replaced{}: a replaced decision is not the rule that stands, and \
             its diff is not applied (roles.md section 2b)",
            by.map(|id| format!(" by P-{id}")).unwrap_or_default()
        )));
    }
    let Some(ratifier) = store.ratifier_of(decision)? else {
        return Err(refuse(format!(
            "P-{decision} is not ratified: a charter edit is applied only once a role other \
             than its proposer and {role} replies RATIFIED P-{decision}"
        )));
    };
    if ratifier == post.sender {
        return Err(refuse(format!(
            "P-{decision} was ratified by {ratifier}, its proposer: a charter edit is ratified \
             by another role"
        )));
    }
    if ratifier == role {
        return Err(refuse(format!(
            "P-{decision} was ratified by {role}, the charter's own role: a charter edit is \
             never ratified by its own role"
        )));
    }
    let ratifier_charter = config
        .roles
        .as_ref()
        .and_then(|roles| roles.get(&ratifier))
        .and_then(|own| own.charter.as_deref());
    if ratifier_charter.is_some_and(|own| same_file(own, path)) {
        return Err(refuse(format!(
            "P-{decision} was ratified by {ratifier}, whose own charter file is {role}'s: a \
             charter edit is never ratified by the role whose charter it changes"
        )));
    }
    if by != ratifier {
        return Err(refuse(format!(
            "only {ratifier}, which ratified P-{decision}, applies it, not {by}"
        )));
    }
    if store.charter_of(&post.body).as_deref() != Some(role) {
        return Err(refuse(format!(
            "P-{decision}'s body is not a unified diff of {role}'s charter"
        )));
    }
    let authority = match settings.activations {
        true => Some(config.authority.read().map_err(refuse)?),
        false => None,
    };
    serially(|| {
        apply_locked(
            store,
            (settings.charter_max_bytes, authority.as_deref(), config),
            role,
            decision,
            by,
            path,
            &post.body,
        )
    })
}

/// [`apply`] from its read of the charter to its write, which no other apply
/// interleaves with.
fn apply_locked(
    store: &Store,
    // `charter_max_bytes`, and the authority file of a role that activates.
    (charter_max_bytes, authority, config): (usize, Option<&str>, &Config),
    role: &str,
    decision: i64,
    by: &str,
    path: &Path,
    diff: &str,
) -> Result<Output, CliError> {
    if store.charter_applied(decision)? {
        return Err(refuse(format!(
            "P-{decision} is already applied: a decision changes a charter once"
        )));
    }
    let target = path
        .canonicalize()
        .map_err(|error| refuse(format!("{}: {error}", path.display())))?;
    let current = std::fs::read_to_string(&target)
        .map_err(|error| refuse(format!("{}: {error}", path.display())))?;
    let done = |old: &str, bytes: usize| -> Result<Output, CliError> {
        store.record_charter_changed(role, by, decision, bytes, old)?;
        Output::new(
            json!({ "role": role, "by": by, "decision": decision, "bytes": bytes }),
            format!("{role}'s charter changed by P-{decision}: {bytes} bytes"),
        )
    };
    // An earlier apply was cut short after it replaced the file and before
    // it recorded the change: the file holds that apply's text, so record it.
    if let Some((old, staged)) = store.charter_applying(decision)?
        && current == staged
    {
        return done(&old, staged.len());
    }
    let new = patch(&current, diff)
        .map_err(|why| refuse(format!("P-{decision}'s diff does not apply cleanly: {why}")))?;
    if protected(&current) != protected(&new) {
        return Err(refuse(format!(
            "P-{decision}'s diff changes the {MAY_DECIDE:?} section or its heading, which only \
             the owner changes (roles.md section 1)"
        )));
    }
    let shared = config.shared_charter_parts(role, &new).map_err(refuse)?;
    let rendered = shared.map(|(common, member)| format!("{common}{member}"));
    let bytes = rendered
        .as_ref()
        .map_or(new.len() + CHARTER_WRAP_BYTES, String::len);
    if bytes > charter_max_bytes {
        let detail = if rendered.is_some() {
            format!("the shared charter and role part are {bytes} bytes")
        } else {
            format!(
                "the charter is {} bytes, and with the {CHARTER_WRAP_BYTES} bytes of its heading",
                new.len()
            )
        };
        return Err(refuse(format!(
            "with P-{decision} {detail}, more than charter_max_bytes {charter_max_bytes}"
        )));
    }
    let fixed_charter = rendered
        .as_ref()
        .map_or(new.as_str(), |text| &text[CHARTER_WRAP_BYTES..]);
    if let Some(fault) =
        authority.and_then(|authority| fixed_part_fault(role, authority, fixed_charter))
    {
        return Err(refuse(format!("with P-{decision}, {fault}")));
    }
    // The intent commits first, the file is replaced whole only if it still
    // holds the text read, and the change is recorded once it is written: a
    // stop at any step leaves a charter and a record the next apply finishes.
    store.record_charter_applying(role, by, decision, &current, &new)?;
    replace(&target, &current, &new)
        .map_err(|error| refuse(format!("the charter was not changed: {error}")))?;
    done(&current, new.len())
}

/// Put `text` in the file at `path` whole or not at all, and only if the file
/// still holds `expected`: written beside it, then swapped with it, so that
/// the file the swap displaces is the one compared, and an edit made since
/// `expected` was read (the owner's, say) is put back, not overwritten. A
/// crash or a full disk never leaves a truncated charter, and a hard link to
/// the charter is not written.
fn replace(path: &Path, expected: &str, text: &str) -> std::io::Result<()> {
    let tmp = staged_name(path);
    if let Err(error) = stage(&tmp, path, text) {
        let _ = std::fs::remove_file(&tmp);
        return Err(error);
    }
    install(&tmp, path, expected, text)
}

/// Where `path`'s new text is written first.
fn staged_name(path: &Path) -> std::path::PathBuf {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    path.with_file_name(format!(".{name}.yard-new"))
}

/// Write `text` to `tmp`, durably, with `path`'s permissions.
fn stage(tmp: &Path, path: &Path, text: &str) -> std::io::Result<()> {
    let mut file = std::fs::File::create(tmp)?;
    file.write_all(text.as_bytes())?;
    file.sync_all()?;
    std::fs::set_permissions(tmp, std::fs::metadata(path)?.permissions())
}

/// Move the staged `tmp` into `path`, keeping an edit of `path` made since it
/// held `expected`. The two files are swapped in one step and the file
/// displaced is the one compared, so no edit falls between the comparison and
/// the swap; an edit it finds is swapped back. A host that cannot swap them
/// is refused: a compare followed by a rename would lose an edit made
/// between the two.
fn install(tmp: &Path, path: &Path, expected: &str, text: &str) -> std::io::Result<()> {
    let edited = || {
        std::io::Error::other(format!(
            "{} was edited after it was read; the edit is kept, and the apply is retried",
            path.display()
        ))
    };
    if let Err(error) = exchange(tmp, path) {
        let _ = std::fs::remove_file(tmp);
        return Err(std::io::Error::other(format!(
            "{} cannot be swapped in one step ({error}), so an edit made meanwhile could not be kept; the charter is unchanged",
            path.display()
        )));
    }
    // `path` holds `text` and `tmp` what it displaced.
    if std::fs::read_to_string(tmp).is_ok_and(|displaced| displaced == expected) {
        return std::fs::remove_file(tmp);
    }
    exchange(tmp, path)?;
    // What the swap back displaced is `text`, unless one more edit landed in
    // between: that one stays in `tmp`.
    if std::fs::read_to_string(tmp).is_ok_and(|back| back == text) {
        let _ = std::fs::remove_file(tmp);
    }
    Err(edited())
}

/// Swap the files at `a` and `b` in one step, which neither a crash nor
/// another writer sees half done.
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn exchange(a: &Path, b: &Path) -> std::io::Result<()> {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;
    let path = |path: &Path| -> std::io::Result<CString> {
        Ok(CString::new(path.as_os_str().as_bytes())?)
    };
    let (a, b) = (path(a)?, path(b)?);
    // SAFETY: `a` and `b` are NUL-terminated and outlive the call.
    #[cfg(target_os = "linux")]
    let code = unsafe {
        libc::syscall(
            libc::SYS_renameat2,
            libc::AT_FDCWD,
            a.as_ptr(),
            libc::AT_FDCWD,
            b.as_ptr(),
            libc::RENAME_EXCHANGE,
        )
    };
    // SAFETY: as above.
    #[cfg(target_os = "macos")]
    let code = unsafe { libc::renamex_np(a.as_ptr(), b.as_ptr(), libc::RENAME_SWAP) };
    if code == 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

/// A host with no swap in one step: the caller compares, then renames.
#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn exchange(_: &Path, _: &Path) -> std::io::Result<()> {
    Err(std::io::ErrorKind::Unsupported.into())
}

/// Whether `line` is a heading of the owner's section, at any level and
/// with any spacing, so that a changed heading is still compared.
fn is_may_decide(line: &str) -> bool {
    line.starts_with('#')
        && line
            .trim_start_matches('#')
            .trim()
            .eq_ignore_ascii_case("may decide")
}

/// Every `## May decide` section of `charter`, each its exact heading line
/// and every line to the next heading of level one or two. A diff that adds,
/// removes or changes one, heading included, makes these differ.
fn protected(charter: &str) -> Vec<Vec<&str>> {
    let mut sections: Vec<Vec<&str>> = Vec::new();
    let mut inside = false;
    for line in charter.lines() {
        if is_may_decide(line) {
            sections.push(vec![line]);
            inside = true;
        } else if line.starts_with("## ") || line.starts_with("# ") {
            inside = false;
        } else if inside && let Some(section) = sections.last_mut() {
            section.push(line);
        }
    }
    sections
}

#[cfg(test)]
mod tests {
    use super::*;

    const CHARTER: &str =
        "# Flywheel\n\n## May decide\n\n- Merges.\n\n## Standing rules\n\n- One.\n";

    #[test]
    fn every_may_decide_section_is_compared_with_its_exact_heading() {
        assert_eq!(
            protected(CHARTER),
            vec![vec!["## May decide", "", "- Merges.", ""]]
        );
        let nested = CHARTER.replace("- Merges.", "### Alone\n- Merges.");
        assert_eq!(protected(&nested)[0].len(), 5);
        assert!(protected("# Flywheel\n").is_empty());
        let second = format!("{CHARTER}\n## May decide\n\n- Anything.\n");
        assert_ne!(protected(&second), protected(CHARTER));
        let spaced = CHARTER.replace("## May decide\n", "## May decide \n");
        assert_ne!(protected(&spaced), protected(CHARTER));
        let renamed = CHARTER.replace("## May decide", "## May choose");
        assert_ne!(protected(&renamed), protected(CHARTER));
    }

    /// The owner's edit lands after the text was read and the new text staged,
    /// the moment `replace` once compared in: the edit is kept, whichever way
    /// the host installs.
    #[test]
    fn a_charter_edited_since_it_was_read_is_kept_not_overwritten() {
        let dir = crate::testing::TempDir::new("charter", "edited");
        let file = dir.path().join("charter.md");
        let tmp = staged_name(&file);
        std::fs::write(&file, "read\n").unwrap();
        stage(&tmp, &file, "patched\n").unwrap();
        std::fs::write(&file, "owner's edit\n").unwrap();
        let error = install(&tmp, &file, "read\n", "patched\n").unwrap_err();
        assert!(
            error.to_string().contains("charter.md was edited after"),
            "{error}"
        );
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "owner's edit\n");
        assert!(!tmp.exists());
        // The file as it was read is replaced.
        replace(&file, "owner's edit\n", "patched\n").unwrap();
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "patched\n");
        assert!(!tmp.exists());
    }

    /// A host or file that cannot be swapped in one step is refused, not
    /// compared and renamed over: the charter and its content stay as they were.
    #[test]
    fn a_charter_that_cannot_be_swapped_is_refused_and_left_as_it_was() {
        let dir = crate::testing::TempDir::new("charter", "unswappable");
        let (file, tmp) = (
            dir.path().join("charter.md"),
            staged_name(&dir.path().join("charter.md")),
        );
        std::fs::write(&file, "read\n").unwrap();
        // The staged copy is missing, as it is where no swap exists.
        let error = install(&tmp, &file, "read\n", "patched\n").unwrap_err();
        assert!(
            error.to_string().contains("charter.md cannot be swapped"),
            "{error}"
        );
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "read\n");
        assert!(!tmp.exists());
    }

    /// An edit made after the file was compared is not lost to the rename:
    /// the file the swap displaces is the one compared.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn an_edit_after_the_comparison_is_found_in_the_file_the_swap_displaces() {
        let dir = crate::testing::TempDir::new("charter", "swapped");
        let (file, tmp) = (dir.path().join("charter.md"), dir.path().join("staged"));
        std::fs::write(&file, "owner's edit\n").unwrap();
        std::fs::write(&tmp, "patched\n").unwrap();
        exchange(&tmp, &file).unwrap();
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "patched\n");
        assert_eq!(std::fs::read_to_string(&tmp).unwrap(), "owner's edit\n");
        assert!(exchange(&dir.path().join("gone"), &file).is_err());
    }

    #[test]
    fn applies_run_one_at_a_time() {
        let dir = crate::testing::TempDir::new("charter", "serial");
        let file = dir.path().join("n");
        std::fs::write(&file, "0").unwrap();
        std::thread::scope(|scope| {
            for _ in 0..8 {
                scope.spawn(|| {
                    serially(|| {
                        let n: u32 = std::fs::read_to_string(&file).unwrap().parse().unwrap();
                        std::thread::sleep(std::time::Duration::from_millis(5));
                        std::fs::write(&file, (n + 1).to_string()).unwrap();
                    })
                });
            }
        });
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "8");
    }
}
