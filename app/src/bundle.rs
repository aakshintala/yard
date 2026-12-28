//! What the app's own bundle says of it, read at run time: the version, the commit and the
//! console's host the install script wrote into `Info.plist` (yard/docs/design/app.md, Install).

use std::path::PathBuf;

/// The version and commit About shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Info {
    pub version: String,
    /// `None` when the bundle does not say, as in a build that is not installed.
    pub commit: Option<String>,
    /// The console's host the app's associated domain names, the only one its passkeys sign in
    /// to; `None` in a build that is not installed (app.md, Sign-in).
    pub(crate) console_host: Option<String>,
}

impl Info {
    /// A build with no bundle: the crate's version and no commit.
    pub(crate) fn unbundled() -> Info {
        Info {
            version: env!("CARGO_PKG_VERSION").into(),
            commit: None,
            console_host: None,
        }
    }
}

/// Where `Info.plist` sits in this app's bundle; `None` on a platform that has no bundle.
fn info_path() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    if cfg!(target_os = "ios") {
        Some(exe.parent()?.join("Info.plist"))
    } else if cfg!(target_os = "macos") {
        Some(exe.parent()?.parent()?.join("Info.plist"))
    } else {
        None
    }
}

/// The bundle's `Info.plist`, or the crate's version with no commit when there is none.
pub(crate) fn embedded() -> Info {
    info_path()
        .and_then(|p| std::fs::read(p).ok())
        .map_or_else(Info::unbundled, |bytes| read(&bytes))
}

/// The string under `key` in an XML property list.
fn string_of(text: &str, key: &str) -> Option<String> {
    let (_, rest) = text.split_once(&format!("<key>{key}</key>"))?;
    let (value, _) = rest
        .trim_start()
        .strip_prefix("<string>")?
        .split_once("</string>")?;
    Some(value.replace("&amp;", "&"))
}

/// The version and commit in an XML `Info.plist`.
pub(crate) fn read(bytes: &[u8]) -> Info {
    let text = String::from_utf8_lossy(bytes);
    Info {
        version: string_of(&text, "CFBundleShortVersionString")
            .unwrap_or_else(|| Info::unbundled().version),
        commit: string_of(&text, "YardCommit"),
        console_host: string_of(&text, "YardConsoleHost").filter(|h| !h.is_empty()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_version_and_commit_from_the_plist() {
        let plist = "<dict>\n\t<key>CFBundleShortVersionString</key>\n\t<string>7.8.9</string>\n\t<key>YardCommit</key>\n\t<string>abc123 with changes</string>\n</dict>";
        let info = read(plist.as_bytes());
        assert_eq!(info.version, "7.8.9");
        assert_eq!(info.commit.as_deref(), Some("abc123 with changes"));
    }

    #[test]
    fn a_plist_with_no_commit_has_none() {
        assert_eq!(read(b"<dict></dict>").commit, None);
        assert_eq!(read(b"<dict></dict>").console_host, None);
    }

    #[test]
    fn reads_the_console_host_from_the_plist() {
        let plist =
            "<dict>\n\t<key>YardConsoleHost</key>\n\t<string>yard.tail0.ts.net</string>\n</dict>";
        assert_eq!(
            read(plist.as_bytes()).console_host.as_deref(),
            Some("yard.tail0.ts.net")
        );
    }
}
