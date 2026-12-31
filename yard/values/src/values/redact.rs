//! Shared text redaction: explicit secrets, live token values, hosts and paths.
//! Configuration assembly and outbound adapters stay above this leaf.

use super::secret_removal::{LogRules, Redactor as SecretRemover};
use std::path::Path;

/// The secret remover could not be built, so the text was not cleaned: its
/// caller refuses the write or the send. It says nothing of the text or the
/// values, so it can be shown and logged as it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("the secret remover could not be built, so nothing was saved or sent")]
pub struct RemoverFailed;

/// What [`Redactor::redact`] removes.
pub struct Redactor<'a> {
    pub known: Known,
    /// Whether a `yard_<kind>_<code>` word is a token yardd issued.
    pub issued: Box<dyn Fn(&str) -> bool + 'a>,
}

/// What a redaction replaced, by kind (t-1896): a host name, a home path cut
/// to `~`, a secret or token replaced by `[secret removed]`, a path inside a
/// worktree cut or masked. Text the sender typed as a mask is not counted.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Masks {
    pub host: usize,
    pub home: usize,
    pub redacted: usize,
    pub worktree: usize,
}

impl Masks {
    /// Each kind replaced, as the notice names it: `[host] x5`, `~ x1`. A
    /// kind replaced none is left out.
    pub fn summary(&self) -> Vec<String> {
        [
            ("[host]", self.host),
            ("~", self.home),
            ("[secret removed]", self.redacted),
            ("worktree path", self.worktree),
        ]
        .into_iter()
        .filter(|(_, count)| *count > 0)
        .map(|(kind, count)| format!("{kind} x{count}"))
        .collect()
    }

    /// `other` added to these counts.
    pub fn add(&mut self, other: Masks) {
        self.host += other.host;
        self.home += other.home;
        self.redacted += other.redacted;
        self.worktree += other.worktree;
    }
}

/// The values a redactor removes that yardd knows when it starts: no test
/// for issued tokens, so storage can keep one and answer
/// that test from its own tokens.
pub struct Known {
    /// Secret values: loaded tokens and the App keys' text.
    secrets: Vec<String>,
    /// The worktrees' root: a path inside a worktree loses everything up to
    /// the repo's root.
    worktrees: Option<String>,
    /// Configured host names and addresses, lowercase, of 4 or more characters.
    hosts: Vec<String>,
    /// The patterns removed beside the built-in shapes: none outside tests.
    rules: LogRules,
}

impl<'a> Redactor<'a> {
    pub fn new(
        secrets: Vec<String>,
        issued: Box<dyn Fn(&str) -> bool + 'a>,
        worktrees: Option<&Path>,
        hosts: Vec<String>,
    ) -> Redactor<'a> {
        Redactor {
            known: Known::new(secrets, worktrees, hosts),
            issued,
        }
    }

    /// `text` with every secret, GitHub token, worktree root, home path and
    /// host name replaced.
    pub fn redact(&self, text: &str) -> Result<String, RemoverFailed> {
        self.redact_with(text, &[])
    }

    /// [`Redactor::redact`], and also every value in `held`: secrets that
    /// exist only while yardd runs, such as GitHub installation tokens.
    pub fn redact_with(&self, text: &str, held: &[String]) -> Result<String, RemoverFailed> {
        self.known.redact(text, held, &*self.issued)
    }
}

impl Known {
    pub fn new(secrets: Vec<String>, worktrees: Option<&Path>, hosts: Vec<String>) -> Known {
        let secrets = secrets
            .into_iter()
            .map(|secret| secret.trim().to_string())
            .filter(|secret| secret.len() >= 8)
            .collect();
        let hosts = hosts
            .into_iter()
            .map(|host| host.to_ascii_lowercase())
            .filter(|host| host.chars().count() >= 4)
            .collect();
        Known {
            secrets,
            worktrees: worktrees.map(|root| root.display().to_string()),
            hosts,
            rules: LogRules::default(),
        }
    }

    /// These values with a remover that can never be built, for the tests
    /// of what a caller does then.
    #[doc(hidden)]
    pub fn unbuildable(mut self) -> Known {
        self.rules.remove = vec!["(".to_string()];
        self
    }

    /// Exact values for the job-output boundary; no host or path masks.
    pub fn into_secrets(self) -> Vec<String> {
        self.secrets
    }

    /// `text` with every secret, every value in `held`, every GitHub token
    /// by its shape, each yard token `issued` accepts, worktree root, home
    /// path and host name replaced.
    pub fn redact(
        &self,
        text: &str,
        held: &[String],
        issued: &dyn Fn(&str) -> bool,
    ) -> Result<String, RemoverFailed> {
        self.redact_hosts(text, held, issued, true)
    }

    /// [`Known::redact`], and with `mask` false a configured host name
    /// stays, a `.ts.net` one too: for `yardd`'s own posts, which name
    /// their hosts (console-api.md, Secrets).
    pub fn redact_hosts(
        &self,
        text: &str,
        held: &[String],
        issued: &dyn Fn(&str) -> bool,
        mask: bool,
    ) -> Result<String, RemoverFailed> {
        Ok(self.redact_hosts_counted(text, held, issued, mask)?.0)
    }

    /// [`Known::redact_hosts`], and what each kind of mask replaced.
    pub fn redact_hosts_counted(
        &self,
        text: &str,
        held: &[String],
        issued: &dyn Fn(&str) -> bool,
        mask: bool,
    ) -> Result<(String, Masks), RemoverFailed> {
        let mut masks = Masks::default();
        let held = held.iter().filter(|secret| secret.len() >= 8);
        let text = secrets_removed(text, &self.rules, held.chain(&self.secrets), &mut masks)?;
        let text = self.words(
            &text,
            |c| c.is_ascii_alphanumeric() || c == '_',
            |word| issued_tokens(word, issued, &mut masks),
        );
        let text = match &self.worktrees {
            Some(root) => inside_worktree(&text, root, &mut masks),
            None => text,
        };
        let text = worker_worktrees(&text, &mut masks);
        let text = home_paths(&text, &mut masks);
        let text = match mask {
            true => mask_hosts(&text, &self.hosts, &mut masks),
            false => text,
        };
        let host_char = |c: char| c.is_ascii_alphanumeric() || c == '-' || c == '.';
        let text = self.words(&text, host_char, |word| {
            let name = word.trim_end_matches('.');
            let lower = name.to_ascii_lowercase();
            let hit = lower.ends_with(".ts.net") && (mask || !self.hosts.contains(&lower));
            hit.then(|| {
                masks.host += 1;
                format!("[host]{}", &word[name.len()..])
            })
        });
        Ok((text, masks))
    }
}

/// Shared job-output secret removal, retaining counts for the sender's notice.
fn secrets_removed<'v>(
    text: &str,
    rules: &LogRules,
    values: impl Iterator<Item = &'v String>,
    masks: &mut Masks,
) -> Result<String, RemoverFailed> {
    let remover =
        SecretRemover::new(rules, values.cloned().collect(), None).map_err(|_| RemoverFailed)?;
    let (text, removed) = remover.remove_output_counted(text);
    masks.redacted += removed as usize;
    Ok(text)
}

/// `word` with each yard token `issued` accepts replaced: a token may sit
/// inside a longer run of letters, digits and underscores.
fn issued_tokens(word: &str, issued: &dyn Fn(&str) -> bool, masks: &mut Masks) -> Option<String> {
    let mut out = String::new();
    let mut from = 0;
    let mut at = 0;
    while let Some(found) = word[at..].find("yard_") {
        let start = at + found;
        // `yard_<kind>_` and a 52-character code, or all the rest.
        let fixed = word[start + 5..]
            .find('_')
            .map(|kind| start + 5 + kind + 1 + TOKEN_CODE)
            .filter(|end| *end <= word.len() && word.is_char_boundary(*end));
        let end = [fixed, Some(word.len())]
            .into_iter()
            .flatten()
            .find(|end| issued(&word[start..*end]));
        match end {
            Some(end) => {
                out.push_str(&word[from..start]);
                out.push_str("[secret removed]");
                masks.redacted += 1;
                from = end;
                at = end;
            }
            None => at = start + 5,
        }
    }
    (from > 0).then(|| out + &word[from..])
}

impl Known {
    /// `text` with each run of `part` characters that `swap` answers for
    /// replaced by its answer.
    fn words(
        &self,
        text: &str,
        part: impl Fn(char) -> bool,
        mut swap: impl FnMut(&str) -> Option<String>,
    ) -> String {
        let mut out = String::with_capacity(text.len());
        let mut rest = text;
        while !rest.is_empty() {
            let end = rest.find(|c: char| !part(c)).unwrap_or(rest.len());
            if end == 0 {
                let c = rest.chars().next().unwrap_or_default();
                out.push(c);
                rest = &rest[c.len_utf8()..];
                continue;
            }
            let word = &rest[..end];
            out.push_str(&swap(word).unwrap_or_else(|| word.to_string()));
            rest = &rest[end..];
        }
        out
    }
}

/// The length of the code in a `yard_<kind>_<code>` token: 32 bytes in base32.
const TOKEN_CODE: usize = 52;

/// The host in a console origin such as `https://box.example:8443/x` or
/// `http://[::1]:8080`.
pub fn origin_host(origin: &str) -> String {
    let rest = origin.split_once("://").map_or(origin, |(_, rest)| rest);
    let authority = rest.split('/').next().unwrap_or_default();
    let authority = authority.rsplit('@').next().unwrap_or_default();
    match authority.strip_prefix('[') {
        Some(inside) => inside.split(']').next().unwrap_or_default().to_string(),
        None => authority.split(':').next().unwrap_or_default().to_string(),
    }
}

/// `text` with each host in `hosts` (lowercase) replaced by `[host]`, where
/// it stands whole: not inside a longer run of letters, digits, `-` and `.`,
/// though a sentence's closing dots may follow it. An IPv6 address is matched
/// whole, colons and all.
fn mask_hosts(text: &str, hosts: &[String], masks: &mut Masks) -> String {
    let lower = text.to_ascii_lowercase();
    let inner = |c: char| c.is_ascii_alphanumeric() || c == '-';
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    while at < text.len() {
        let before = text[..at].chars().last();
        let hit = hosts
            .iter()
            .filter(|host| lower[at..].starts_with(host.as_str()))
            .filter(|_| !before.is_some_and(|c| inner(c) || c == '.'))
            .filter(|host| {
                let after = text[at + host.len()..].trim_start_matches('.');
                !after.starts_with(inner)
            })
            .max_by_key(|host| host.len());
        match hit {
            Some(host) => {
                masks.host += 1;
                out.push_str("[host]");
                at += host.len();
            }
            None => {
                let c = text[at..].chars().next().unwrap_or_default();
                out.push(c);
                at += c.len_utf8();
            }
        }
    }
    out
}

/// `text` with each `<root>/<owner>/<repo>/<ticket>/` cut, so a path inside
/// a worktree reads from the repo's root, and a worktree's own path is `.`.
fn inside_worktree(text: &str, root: &str, masks: &mut Masks) -> String {
    let root = root.trim_end_matches('/');
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find(root) {
        out.push_str(&rest[..at]);
        let after = &rest[at + root.len()..];
        let path_end = after.find(char::is_whitespace).unwrap_or(after.len());
        let parts: Vec<&str> = after[..path_end].splitn(5, '/').collect();
        masks.worktree += 1;
        match parts.as_slice() {
            ["", _, _, _, inner] => {
                out.push_str(inner);
                rest = &after[path_end..];
            }
            ["", _, _, ticket] if !ticket.is_empty() => {
                out.push('.');
                rest = &after[path_end..];
            }
            _ => {
                out.push_str("[path]");
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

/// `text` with each path inside a worktree of any root cut to read from the
/// repo's root. A worker's `worktrees` root is its own, so yardd cannot know
/// it, but the layout is fixed: a path with at least a root, an owner and a
/// repo before a `t-<n>` segment is `<root>/<owner>/<repo>/t-<n>/<inner>`.
fn worker_worktrees(text: &str, masks: &mut Masks) -> String {
    let path_char = |c: char| !(c.is_whitespace() || "`'\"(),;<>[]".contains(c));
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    let mut prev: Option<char> = None;
    while let Some(c) = rest.chars().next() {
        let starts = c == '/'
            && !prev
                .is_some_and(|p| p.is_alphanumeric() || matches!(p, '_' | '-' | '.' | ':' | '/'));
        if starts {
            let end = rest.find(|c: char| !path_char(c)).unwrap_or(rest.len());
            let end = rest[..end].trim_end_matches(['.', ':']).len();
            let segments: Vec<&str> = rest[..end].split('/').collect();
            let ticket = segments
                .iter()
                .enumerate()
                .skip(4)
                .position(|(_, segment)| {
                    segment
                        .strip_prefix("t-")
                        .is_some_and(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()))
                });
            if let Some(at) = ticket.map(|at| at + 4) {
                masks.worktree += 1;
                match segments.get(at + 1..) {
                    Some([]) | None => out.push('.'),
                    Some(inner) => out.push_str(&inner.join("/")),
                }
                rest = &rest[end..];
                prev = out.chars().last();
                continue;
            }
        }
        out.push(c);
        rest = &rest[c.len_utf8()..];
        prev = Some(c);
    }
    out
}

/// `text` with each `/Users/<x>` and `/home/<x>` prefix replaced by `~`.
fn home_paths(text: &str, masks: &mut Masks) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    loop {
        let found = ["/Users/", "/home/"]
            .iter()
            .filter_map(|prefix| rest.find(prefix).map(|at| (at, prefix.len())))
            .min();
        let Some((at, length)) = found else {
            out.push_str(rest);
            return out;
        };
        let before = rest[..at].chars().last();
        let bounded = !before.is_some_and(|c| c.is_alphanumeric() || matches!(c, '_' | '-' | '.'));
        let after = &rest[at + length..];
        let name = after
            .find(|c: char| c == '/' || c.is_whitespace() || "`'\"),;:".contains(c))
            .unwrap_or(after.len());
        match bounded && name > 0 {
            true => {
                masks.home += 1;
                out.push_str(&rest[..at]);
                out.push('~');
                rest = &after[name..];
            }
            false => {
                out.push_str(&rest[..at + length]);
                rest = after;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TOKEN: &str = "yard_role_abcdefghijklmnopqrstuvwxyz234567abcdefghijklmnopqrst";

    fn redactor() -> Redactor<'static> {
        Redactor::new(
            vec!["ghs_loadedsecretvalue".to_string()],
            Box::new(|word| word == TOKEN),
            Some(Path::new("/Users/someone/yard-run/worktrees")),
            vec!["lane-host".to_string(), "box".to_string()],
        )
    }

    #[test]
    fn many_held_tokens_are_removed() {
        let mut state = 1u64;
        let tokens: Vec<String> = (0..2000)
            .map(|_| {
                let mut token = String::from("ghs_");
                for _ in 0..2000 {
                    state = state.wrapping_mul(6364136223846793005).wrapping_add(1);
                    token.push(
                        b"abcdefghijklmnopqrstuvwxyz0123456789"[(state >> 32) as usize % 36]
                            as char,
                    );
                }
                token
            })
            .collect();
        let input = tokens.join(" ");
        let redactor = Redactor::new(Vec::new(), Box::new(|_| false), None, Vec::new());
        assert_eq!(
            redactor.redact_with(&input, &tokens).unwrap(),
            vec!["[secret removed]"; 2000].join(" ")
        );
    }

    #[test]
    fn known_values_and_home_paths_are_replaced() {
        let text = format!(
            "Token {TOKEN} and ghs_loadedsecretvalue. Edited \
             /Users/someone/yard-run/worktrees/acme/app/t-3/src/a.rs and \
             /home/stranger/notes.txt; ran on LANE-HOST. and node.tail1234.ts.net."
        );
        assert_eq!(
            redactor().redact(&text).unwrap(),
            "Token [secret removed] and [secret removed]. Edited src/a.rs and ~/notes.txt; ran on \
             [host]. and [host]."
        );
    }

    #[test]
    fn github_tokens_are_removed_by_shape_as_well_as_by_value() {
        let redactor = Redactor::new(Vec::new(), Box::new(|_| false), None, Vec::new());
        let part = "Ab1-_".repeat(8);
        let tokens = [
            format!("ghs_{}", "a1B2".repeat(9)),
            format!("ghs_1234567_{part}.{part}.{part}"),
            format!("github_pat_{}", "Ab1_".repeat(10)),
        ];
        for token in &tokens {
            for (before, after) in [
                ("", ""),
                (r#"{"token":""#, r#""}"#),
                ("https://x-access-token:", "@github.com/acme/app.git"),
                ("The job saw ", "."),
            ] {
                assert_eq!(
                    redactor.redact(&format!("{before}{token}{after}")).unwrap(),
                    format!("{before}[secret removed]{after}")
                );
            }
        }
        assert_eq!(redactor.redact("ghs_x stays").unwrap(), "ghs_x stays");
    }

    #[test]
    fn a_github_token_is_removed_whole_when_a_value_matches_part_of_it() {
        let token = format!("ghs_{}", "a1B2".repeat(9));
        let loaded = token[12..24].to_string();
        let redactor = Redactor::new(vec![loaded], Box::new(|_| false), None, Vec::new());
        let text = format!("saw {token}.");
        assert_eq!(redactor.redact(&text).unwrap(), "saw [secret removed].");
        let held = [token[..12].to_string(), token[8..20].to_string()];
        assert_eq!(
            redactor.redact_with(&text, &held).unwrap(),
            "saw [secret removed]."
        );
    }

    #[test]
    fn an_issued_token_inside_a_longer_word_is_replaced() {
        let text = format!(
            "prefixyard_worker_{}x and {TOKEN}.",
            &TOKEN["yard_role_".len()..]
        );
        let issued = "yard_worker_abcdefghijklmnopqrstuvwxyz234567abcdefghijklmnopqrst";
        let redactor = Redactor::new(
            Vec::new(),
            Box::new(move |word| word == issued || word == TOKEN),
            None,
            Vec::new(),
        );
        assert_eq!(
            redactor.redact(&text).unwrap(),
            "prefix[secret removed]x and [secret removed]."
        );
        assert_eq!(
            redactor.redact(&format!("a_{issued}")).unwrap(),
            "a_[secret removed]"
        );
    }

    #[test]
    fn ipv6_hosts_and_origins_are_replaced() {
        let redactor = Redactor::new(
            Vec::new(),
            Box::new(|_| false),
            None,
            vec![
                "fd7a:115c:a1e0::1".to_string(),
                origin_host("http://[fd00::abcd]:8080/x"),
                origin_host("https://Box.Example:8443/y"),
            ],
        );
        assert_eq!(origin_host("http://[::1]:8080"), "::1");
        assert_eq!(redactor.redact("at fd00::ABCD ok").unwrap(), "at [host] ok");
        assert_eq!(
            redactor
                .redact(
                    "bound [fd7a:115c:a1e0::1]:9000, FD7A:115C:A1E0::1. and http://box.example:8443"
                )
                .unwrap(),
            "bound [[host]]:9000, [host]. and http://[host]:8443"
        );
        assert_eq!(
            redactor.redact("a fd7a:115c:a1e0::10 b").unwrap(),
            "a fd7a:115c:a1e0::10 b"
        );
    }

    #[test]
    fn a_path_in_another_hosts_worktree_root_is_cut_to_the_repo() {
        let redactor = redactor();
        assert_eq!(
            redactor.redact(
                "Edited /opt/worker/worktrees/acme/app/t-3/src/a.rs:4:2, (/srv/w/o/r/t-12/x/y.rs) \
                 and /srv/w/o/r/t-9 ok. Not /acme/app/t-3/src or https://h.example/o/r/t-3/x."
            ).unwrap(),
            "Edited src/a.rs:4:2, (x/y.rs) and . ok. Not /acme/app/t-3/src or https://h.example/o/r/t-3/x."
        );
    }

    #[test]
    fn each_kind_replaced_is_counted_and_nothing_else() {
        let redactor = redactor();
        let token = format!("ghs_{}", "a1B2".repeat(9));
        let text = format!(
            "{TOKEN} {token} ghs_loadedsecretvalue. \
             /Users/someone/yard-run/worktrees/acme/app/t-3/src/a.rs, \
             /srv/w/o/r/t-12/x/y.rs, /home/stranger/notes.txt, \
             LANE-HOST and node.tail1234.ts.net. [host] ~ [secret removed]"
        );
        let issued = |word: &str| word == TOKEN;
        let (out, masks) = redactor
            .known
            .redact_hosts_counted(&text, &[], &issued, true)
            .unwrap();
        assert_eq!(
            out,
            "[secret removed] [secret removed] [secret removed]. src/a.rs, x/y.rs, ~/notes.txt, [host] and [host]. [host] ~ [secret removed]"
        );
        assert_eq!(
            masks.summary(),
            [
                "[host] x2",
                "~ x1",
                "[secret removed] x3",
                "worktree path x2"
            ]
        );
    }

    #[test]
    fn ordinary_words_and_short_or_partial_names_pass() {
        let text = "yard merged acme/yard on the box; lane-hosting, /root/x, \
                    yard_role_unknown and /srv/home/x stay.";
        assert_eq!(redactor().redact(text).unwrap(), text);
    }
}
