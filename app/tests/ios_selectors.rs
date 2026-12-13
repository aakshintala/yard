//! Every selector `src/platform/ios.rs` sends with `msg_send!` is declared in the iPhone SDK's
//! headers (UIKit, Foundation, PhotosUI), as a method or as a property's getter or setter. A
//! selector no class answers aborts the app on the phone (t-727: `setTargetOverride:` on
//! `UIPasteControlConfiguration` crashed every thread). The check is by name across those
//! frameworks, not per class. It needs Xcode's iPhone SDK and skips, saying so, without it.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::process::Command;

const FRAMEWORKS: &[&str] = &["UIKit", "Foundation", "PhotosUI"];

fn sdk() -> Option<PathBuf> {
    let out = Command::new("xcrun")
        .args(["--sdk", "iphoneos", "--show-sdk-path"])
        .output()
        .ok()?;
    let path = PathBuf::from(String::from_utf8(out.stdout).ok()?.trim());
    (out.status.success() && path.is_dir()).then_some(path)
}

/// The text from `open` (just past an opening bracket) to its matching close, at depth 0.
fn balanced(s: &str, open: usize) -> &str {
    let mut depth = 0i32;
    for (i, c) in s[open..].char_indices() {
        match c {
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' if depth == 0 => return &s[open..open + i],
            ')' | ']' | '}' => depth -= 1,
            _ => {}
        }
    }
    &s[open..]
}

/// `s` with every nested bracket's contents removed, so only its top level is left.
fn top_level(s: &str) -> String {
    let mut depth = 0i32;
    let mut out = String::new();
    for c in s.chars() {
        match c {
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => depth -= 1,
            _ if depth == 0 => out.push(c),
            _ => {}
        }
    }
    out
}

fn is_ident(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

/// The keyword parts (`name:`, not `::`) of `s`, joined into a selector.
fn keywords(s: &str) -> String {
    let b: Vec<char> = s.chars().collect();
    let mut sel = String::new();
    for i in 0..b.len() {
        let single = b[i] == ':'
            && b.get(i + 1) != Some(&':')
            && (i == 0 || b[i - 1] != ':')
            && i > 0
            && is_ident(b[i - 1]);
        if single {
            let start = (0..i).rev().take_while(|&j| is_ident(b[j])).last().unwrap();
            sel.extend(&b[start..i]);
            sel.push(':');
        }
    }
    sel
}

/// Each selector a `msg_send!` in `source` sends.
fn sent(source: &str) -> Vec<String> {
    let mut sels = Vec::new();
    for (at, _) in source.match_indices("msg_send![") {
        let body = top_level(balanced(source, at + "msg_send![".len()));
        let Some((_, rest)) = body.split_once(',') else {
            continue;
        };
        let sel = keywords(rest);
        sels.push(if sel.is_empty() {
            rest.trim().to_string()
        } else {
            sel
        });
    }
    sels
}

/// `s` without macro calls (`API_AVAILABLE(ios(16.0))`) or bare upper-case macros.
fn strip_macros(s: &str) -> String {
    let mut out = String::new();
    let mut rest = s;
    while let Some(c) = rest.chars().next() {
        let word: String = rest.chars().take_while(|&c| is_ident(c)).collect();
        if word.is_empty() {
            out.push(c);
            rest = &rest[c.len_utf8()..];
            continue;
        }
        rest = &rest[word.len()..];
        let is_macro = word.len() > 2
            && word.contains('_')
            && word
                .chars()
                .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_');
        if !is_macro {
            out.push_str(&word);
        } else if let Some(args) = rest.trim_start().strip_prefix('(') {
            let inner = balanced(args, 0);
            rest = &args[(inner.len() + 1).min(args.len())..];
        }
    }
    out
}

/// `text` without `//` and `/* */` comments or preprocessor lines.
fn without_comments(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(at) = rest.find("/*") {
        out.push_str(&rest[..at]);
        rest = rest[at..]
            .find("*/")
            .map_or("", |end| &rest[at + end + 2..]);
    }
    out.push_str(rest);
    out.lines()
        .map(|l| l.split_once("//").map_or(l, |(code, _)| code))
        .filter(|l| !l.trim_start().starts_with('#'))
        .collect::<Vec<_>>()
        .join("\n")
}

/// Every selector the headers under `dir` declare.
fn declared(dir: &Path, into: &mut HashSet<String>) {
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let path = entry.path();
        if path.is_dir() {
            declared(&path, into);
        } else if path.extension().is_some_and(|e| e == "h") {
            let text = without_comments(&std::fs::read_to_string(&path).unwrap_or_default());
            for chunk in text.split([';', '{', '}']) {
                // The declaration starts on its first line that opens one; lines before it are
                // `@interface`, `#if` and the like.
                let lines: Vec<&str> = chunk.lines().map(str::trim).collect();
                let Some(first) = lines
                    .iter()
                    .position(|l| l.starts_with(['-', '+']) || l.starts_with("@property"))
                else {
                    continue;
                };
                let decl = strip_macros(&lines[first..].join(" "));
                if let Some(method) = decl.strip_prefix(['-', '+']) {
                    method_selector(method.trim(), into);
                } else if let Some(prop) = decl.strip_prefix("@property") {
                    property_selectors(prop, into);
                }
            }
        }
    }
}

fn method_selector(method: &str, into: &mut HashSet<String>) {
    let Some(ret) = method.strip_prefix('(') else {
        return;
    };
    let after = &ret[(balanced(ret, 0).len() + 1).min(ret.len())..];
    let sel = keywords(&top_level(after));
    if sel.is_empty() {
        let name: String = after.trim().chars().take_while(|&c| is_ident(c)).collect();
        into.insert(name);
    } else {
        into.insert(sel);
    }
}

fn property_selectors(prop: &str, into: &mut HashSet<String>) {
    let prop = prop.trim();
    let (attrs, decl) = match prop.strip_prefix('(') {
        Some(p) => {
            let attrs = balanced(p, 0);
            (attrs, &p[(attrs.len() + 1).min(p.len())..])
        }
        None => ("", prop),
    };
    // A block property names itself in `(^name)`; any other ends with its name.
    let name: String = match decl.find("(^") {
        Some(at) => decl[at + 2..]
            .chars()
            .take_while(|&c| is_ident(c))
            .collect(),
        None => {
            let rev: String = decl
                .trim_end()
                .chars()
                .rev()
                .take_while(|&c| is_ident(c))
                .collect();
            rev.chars().rev().collect()
        }
    };
    if name.is_empty() {
        return;
    }
    let attr = |key: &str| {
        attrs
            .split(',')
            .find_map(|a| a.trim().strip_prefix(key).map(|v| v.trim().to_string()))
    };
    into.insert(attr("getter=").unwrap_or_else(|| name.clone()));
    if !attrs.split(',').any(|a| a.trim() == "readonly") {
        let mut chars = name.chars();
        let first = chars.next().unwrap().to_ascii_uppercase();
        into.insert(attr("setter=").unwrap_or_else(|| format!("set{first}{}:", chars.as_str())));
    }
}

#[test]
fn every_selector_sent_is_in_the_sdk_headers() {
    let Some(sdk) = sdk() else {
        eprintln!("skipped: no iPhone SDK (xcrun --sdk iphoneos)");
        return;
    };
    let mut known = HashSet::new();
    for fw in FRAMEWORKS {
        declared(
            &sdk.join(format!("System/Library/Frameworks/{fw}.framework/Headers")),
            &mut known,
        );
    }
    assert!(
        known.contains("setTarget:"),
        "the header scan found UIPasteControl's target"
    );
    let source =
        std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("src/platform/ios.rs"))
            .unwrap();
    let sels = sent(&source);
    assert!(sels.len() > 40, "found the msg_send! calls: {sels:?}");
    let missing: Vec<_> = sels.iter().filter(|s| !known.contains(*s)).collect();
    assert!(
        missing.is_empty(),
        "not in the iPhone SDK's headers: {missing:?}"
    );
}

#[test]
fn a_selector_no_header_declares_is_caught() {
    let sels = sent("msg_send![&*config, setTargetOverride: &*target]; msg_send![x, new];");
    assert_eq!(sels, ["setTargetOverride:", "new"]);
    let sels = sent("msg_send![a, b: None::<&Block<dyn Fn()>>, c: f(x, y)]");
    assert_eq!(sels, ["b:c:"]);
    let mut known = HashSet::new();
    property_selectors(
        "(nonatomic, nullable, weak) id<UIPasteConfigurationSupporting> target",
        &mut known,
    );
    property_selectors("(nonatomic, readonly) NSString *name", &mut known);
    property_selectors("(nonatomic, getter=isOn) BOOL on", &mut known);
    method_selector(
        "(instancetype)initWithConfiguration:(UIPasteControlConfiguration *)configuration",
        &mut known,
    );
    let want = [
        "target",
        "setTarget:",
        "name",
        "isOn",
        "setOn:",
        "initWithConfiguration:",
    ];
    assert_eq!(known, want.iter().map(|s| s.to_string()).collect());
}
