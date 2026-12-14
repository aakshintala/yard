//! Every selector `src/platform/ios.rs` sends with `msg_send!` is declared in the iPhone SDK's
//! headers (UIKit, Foundation, PhotosUI), as a method or as a property's getter or setter. A
//! selector no class answers aborts the app on the phone (t-727: `setTargetOverride:` on
//! `UIPasteControlConfiguration` crashed every thread).
//!
//! A send whose receiver's class the source names (`AnyClass::get(c"X")`, or a local made from
//! one with `alloc`, `new` and `init…`) must be answered by that class or a class or protocol
//! above it; any other receiver is checked by name across the frameworks. That check needs
//! Xcode's iPhone SDK and skips, saying so, without it. A second test needs no SDK, so the
//! required Linux job runs it: the paste target is set on the `UIPasteControl`, never on its
//! configuration.

use std::collections::{HashMap, HashSet};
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

/// The index of the first comma of `s` outside any bracket.
fn first_comma(s: &str) -> Option<usize> {
    let mut depth = 0i32;
    for (i, c) in s.char_indices() {
        match c {
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => depth -= 1,
            ',' if depth == 0 => return Some(i),
            _ => {}
        }
    }
    None
}

/// One `msg_send!`: the selector, and the class of its receiver when the source shows it.
#[derive(Debug, PartialEq)]
struct Send {
    sel: String,
    class: Option<String>,
}

/// The class a receiver expression names: a class lookup (`AnyClass::get(c"X")?`), or a local
/// bound earlier from one.
fn receiver_class(recv: &str, vars: &HashMap<String, String>) -> Option<(String, bool)> {
    const GET: &str = "AnyClass::get(c\"";
    if let Some(i) = recv.find(GET) {
        let name = &recv[i + GET.len()..];
        return Some((name[..name.find('"')?].to_string(), true));
    }
    let id: String = recv
        .trim()
        .trim_start_matches(['&', '*'])
        .chars()
        .take_while(|&c| is_ident(c))
        .collect();
    vars.get(&id).map(|c| (c.clone(), false))
}

/// The name a `msg_send!` at `at` is bound to by a `let` in the same statement.
fn bound_name(source: &str, at: usize) -> Option<String> {
    let before = &source[..at];
    let stmt = &before[before.rfind([';', '{', '}']).map_or(0, |i| i + 1)..];
    let rest = stmt[stmt.find("let ")? + 4..].trim_start();
    let rest = rest.strip_prefix("mut ").unwrap_or(rest).trim_start();
    let name: String = rest.chars().take_while(|&c| is_ident(c)).collect();
    let next = rest[name.len()..].trim_start().chars().next()?;
    (!name.is_empty() && (next == ':' || next == '=')).then_some(name)
}

/// Each `msg_send!` in `source`, in order. A local bound from `msg_send![AnyClass::get(c"X")?,
/// alloc]` or `new`, or from an `init…` sent to such a local, has class `X`.
fn sends(source: &str) -> Vec<Send> {
    let mut out = Vec::new();
    let mut vars: HashMap<String, String> = HashMap::new();
    for (at, _) in source.match_indices("msg_send![") {
        let raw = balanced(source, at + "msg_send![".len());
        let Some(comma) = first_comma(raw) else {
            continue;
        };
        let rest = &top_level(raw)[first_comma(&top_level(raw)).unwrap() + 1..];
        let sel = keywords(rest);
        let sel = if sel.is_empty() {
            rest.trim().to_string()
        } else {
            sel
        };
        let recv = receiver_class(&raw[..comma], &vars);
        if let Some(name) = bound_name(source, at) {
            match &recv {
                Some((class, literal))
                    if (*literal && (sel == "alloc" || sel == "new"))
                        || sel.starts_with("init") =>
                {
                    vars.insert(name, class.clone());
                }
                _ => {
                    vars.remove(&name);
                }
            }
        }
        out.push(Send {
            sel,
            class: recv.map(|(class, _)| class),
        });
    }
    out
}

/// Each selector a `msg_send!` in `source` sends.
fn sent(source: &str) -> Vec<String> {
    sends(source).into_iter().map(|s| s.sel).collect()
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

/// What the headers declare: every selector, those each class or protocol declares itself, and
/// what each adopts or inherits from.
#[derive(Default)]
struct Headers {
    all: HashSet<String>,
    own: HashMap<String, HashSet<String>>,
    above: HashMap<String, Vec<String>>,
}

impl Headers {
    /// Whether `class` answers `sel`: it declares it, or a class or protocol above it does.
    fn answers(&self, class: &str, sel: &str) -> bool {
        let mut seen = HashSet::new();
        let mut todo = vec![class.to_string()];
        while let Some(c) = todo.pop() {
            if !seen.insert(c.clone()) {
                continue;
            }
            if self.own.get(&c).is_some_and(|s| s.contains(sel)) {
                return true;
            }
            todo.extend(self.above.get(&c).into_iter().flatten().cloned());
        }
        false
    }
}

/// The container an `@interface` or `@protocol` line opens: its name, and what it inherits.
fn container(rest: &str, h: &mut Headers) -> Option<String> {
    let rest = rest.trim();
    let name: String = rest.chars().take_while(|&c| is_ident(c)).collect();
    if name.is_empty() {
        return None;
    }
    let tail = rest[name.len()..].trim_start();
    if !tail.starts_with('(') {
        let above = h.above.entry(name.clone()).or_default();
        if let Some((_, after)) = tail.split_once(':') {
            above.push(
                after
                    .trim_start()
                    .chars()
                    .take_while(|&c| is_ident(c))
                    .collect(),
            );
        }
        if let (Some(open), Some(close)) = (tail.find('<'), tail.rfind('>')) {
            above.extend(
                tail[open + 1..close]
                    .split(|c: char| !is_ident(c))
                    .filter(|w| !w.is_empty())
                    .map(str::to_string),
            );
        }
    }
    Some(name)
}

/// The selectors one header's text declares, into `h`.
fn scan_header(text: &str, h: &mut Headers) {
    let text = without_comments(text);
    let mut current: Option<String> = None;
    for chunk in text.split([';', '{', '}']) {
        // The declaration starts on its first line that opens one; lines before it are
        // `@interface`, `@end`, `#if` and the like.
        let lines: Vec<&str> = chunk.lines().map(str::trim).collect();
        let first = lines
            .iter()
            .position(|l| l.starts_with(['-', '+']) || l.starts_with("@property"));
        for line in &lines[..first.unwrap_or(lines.len())] {
            if line.starts_with("@end") {
                current = None;
            } else if let Some(i) = line.find("@interface") {
                current = container(&line[i + "@interface".len()..], h);
            } else if let Some(rest) = line.strip_prefix("@protocol") {
                current = container(rest, h);
            }
        }
        let Some(first) = first else {
            continue;
        };
        let decl = strip_macros(&lines[first..].join(" "));
        let mut found = HashSet::new();
        if let Some(method) = decl.strip_prefix(['-', '+']) {
            method_selector(method.trim(), &mut found);
        } else if let Some(prop) = decl.strip_prefix("@property") {
            property_selectors(prop, &mut found);
        }
        h.all.extend(found.iter().cloned());
        if let Some(c) = &current {
            h.own.entry(c.clone()).or_default().extend(found);
        }
    }
}

/// Every header under `dir`, into `h`.
fn declared(dir: &Path, h: &mut Headers) {
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let path = entry.path();
        if path.is_dir() {
            declared(&path, h);
        } else if path.extension().is_some_and(|e| e == "h") {
            scan_header(&std::fs::read_to_string(&path).unwrap_or_default(), h);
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

fn ios_source() -> String {
    std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("src/platform/ios.rs"))
        .unwrap()
}

#[test]
fn every_selector_sent_is_in_the_sdk_headers() {
    let Some(sdk) = sdk() else {
        eprintln!("skipped: no iPhone SDK (xcrun --sdk iphoneos)");
        return;
    };
    let mut known = Headers::default();
    for fw in FRAMEWORKS {
        declared(
            &sdk.join(format!("System/Library/Frameworks/{fw}.framework/Headers")),
            &mut known,
        );
    }
    declared(&sdk.join("usr/include/objc"), &mut known);
    assert!(
        known.answers("UIPasteControl", "setTarget:")
            && !known.answers("UIPasteControlConfiguration", "setTarget:"),
        "the header scan found UIPasteControl's target, and not the configuration's"
    );
    let sends = sends(&ios_source());
    assert!(sends.len() > 40, "found the msg_send! calls: {sends:?}");
    let missing: Vec<_> = sends
        .iter()
        .filter(|s| match &s.class {
            Some(class) => !known.answers(class, &s.sel),
            None => !known.all.contains(&s.sel),
        })
        .collect();
    assert!(
        missing.is_empty(),
        "not answered by their receiver's class in the iPhone SDK's headers (or, with no class \
         shown, in any header): {missing:?}"
    );
}

/// The paste target is the control's own `target`; the configuration has no such property
/// (t-727). Needs no SDK, so the required Linux job runs it.
#[test]
fn the_paste_target_is_set_on_the_control_and_not_its_configuration() {
    let sends = sends(&ios_source());
    let to = |class: &str, sel: &str| {
        sends
            .iter()
            .filter(|s| s.sel == sel && s.class.as_deref() == Some(class))
            .count()
    };
    assert_eq!(to("UIPasteControl", "setTarget:"), 1, "{sends:?}");
    for sel in ["setTarget:", "setTargetOverride:"] {
        assert_eq!(
            to("UIPasteControlConfiguration", sel),
            0,
            "{sel} on the configuration"
        );
    }
}

#[test]
fn a_selector_sent_to_the_wrong_class_is_caught() {
    let mut h = Headers::default();
    scan_header(
        "@interface Base : NSObject\n@property (nonatomic) id target;\n@end\n\
         @interface Control : Base <Wired>\n- (instancetype)initWithConfiguration:(id)c;\n@end\n\
         @interface Config : NSObject\n@property (nonatomic) NSInteger displayMode;\n@end\n\
         @protocol Wired\n- (void)wire;\n@end\n\
         @interface Config (More)\n- (void)extra;\n@end",
        &mut h,
    );
    assert!(h.answers("Control", "setTarget:"), "inherited from Base");
    assert!(h.answers("Control", "wire"), "from an adopted protocol");
    assert!(h.answers("Config", "extra"), "from a category");
    assert!(!h.answers("Config", "setTarget:"), "Config has no target");
    let src = "let alloc: A = msg_send![AnyClass::get(c\"Control\")?, alloc];\n\
               let control: B = msg_send![alloc, initWithConfiguration: &*config];\n\
               let _: () = msg_send![&*control, setTarget: &*t];\n\
               let config: C = msg_send![AnyClass::get(c\"Config\")?, new];\n\
               let _: () = msg_send![&*config, setTarget: &*t];\n\
               let _: () = msg_send![&*other, setTarget: &*t];";
    let classes: Vec<_> = sends(src).into_iter().map(|s| s.class).collect();
    let (c, f) = (Some("Control".to_string()), Some("Config".to_string()));
    assert_eq!(classes, [c.clone(), c.clone(), c, f.clone(), f, None]);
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
