//! Serving the separately installed, public web app bundle.
//!
//! Edit for the `/app/` file handling contract in console-api.md.

use std::ffi::CString;
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::os::fd::{AsRawFd, FromRawFd};
use std::path::Path;

use ring::digest::{Context, SHA256};

use super::{Answer, CSP, write};

fn open(root: &Path, path: &str) -> io::Result<File> {
    let mut dir = File::open(root)?;
    let parts: Vec<_> = path.split('/').collect();
    for (i, part) in parts.iter().enumerate() {
        if part.is_empty()
            || *part == "."
            || *part == ".."
            || part.contains('%')
            || part.contains('\\')
        {
            return Err(io::ErrorKind::NotFound.into());
        }
        let name = CString::new(*part).map_err(|_| io::ErrorKind::NotFound)?;
        let flags = libc::O_RDONLY
            | libc::O_CLOEXEC
            | libc::O_NOFOLLOW
            | libc::O_NONBLOCK
            | if i + 1 < parts.len() {
                libc::O_DIRECTORY
            } else {
                0
            };
        // Each component is opened relative to its already-open parent, without following links.
        let fd = unsafe { libc::openat(dir.as_raw_fd(), name.as_ptr(), flags) };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        dir = unsafe { File::from_raw_fd(fd) };
    }
    if !dir.metadata()?.is_file() {
        return Err(io::ErrorKind::NotFound.into());
    }
    Ok(dir)
}

fn accepts_gzip(value: &str) -> bool {
    let mut explicit = None;
    let mut wildcard = None;
    for part in value.split(',') {
        let mut pieces = part.trim().split(';');
        let name = pieces.next().unwrap_or("").trim();
        let mut quality = 1.0_f32;
        for parameter in pieces {
            if let Some((key, value)) = parameter.trim().split_once('=')
                && key.trim().eq_ignore_ascii_case("q")
            {
                quality = value.trim().parse().unwrap_or(0.0);
            }
        }
        if name.eq_ignore_ascii_case("gzip") {
            explicit = Some(quality);
        } else if name == "*" {
            wildcard = Some(quality);
        }
    }
    explicit.or(wildcard).is_some_and(|quality| quality > 0.0)
}

pub(super) fn serve(
    out: &mut impl Write,
    root: &Path,
    method: &str,
    path: &str,
    encoding: &str,
    condition: &str,
) -> io::Result<()> {
    let csp = format!("{CSP}; script-src 'self' 'wasm-unsafe-eval'");
    let plain = |status, body: &str| Answer {
        csp: Some(csp.clone()),
        ..Answer::new(status, "text/plain; charset=utf-8", body)
    };
    if method != "GET" && method != "HEAD" {
        let answer = Answer {
            allow: Some("GET, HEAD"),
            ..plain(405, "Method Not Allowed\n")
        };
        return write(out, &answer, false, false);
    }
    if path == "/app" {
        let answer = Answer {
            location: Some("/app/".into()),
            ..plain(303, "")
        };
        return write(out, &answer, method == "HEAD", false);
    }
    let name = path.strip_prefix("/app/").unwrap_or("");
    let name = if name.is_empty() { "index.html" } else { name };
    let fallback = || {
        plain(
            404,
            if name == "index.html" {
                "The web app is not installed on this Yard.\n"
            } else {
                "Not Found\n"
            },
        )
    };
    let mut file = match open(root, name) {
        Ok(file) => file,
        Err(_) => return write(out, &fallback(), method == "HEAD", false),
    };
    let mut gzip = false;
    if accepts_gzip(encoding)
        && let Ok(compressed) = open(root, &format!("{name}.gz"))
    {
        file = compressed;
        gzip = true;
    }
    let mut hash = Context::new(&SHA256);
    let mut length = 0_u64;
    let mut buffer = [0u8; 16384];
    loop {
        let n = file.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        hash.update(&buffer[..n]);
        length += n as u64;
    }
    let tag: String = hash
        .finish()
        .as_ref()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    let tag = format!("\"{tag}\"");
    let matches = condition
        .split(',')
        .any(|s| s.trim() == tag || s.trim() == "*");
    let status = if matches {
        "304 Not Modified"
    } else {
        "200 OK"
    };
    let typ = match Path::new(name).extension().and_then(|ext| ext.to_str()) {
        Some("html") => "text/html; charset=utf-8",
        Some("js") => "text/javascript; charset=utf-8",
        Some("wasm") => "application/wasm",
        Some("ttf") => "font/ttf",
        _ => "application/octet-stream",
    };
    write!(
        out,
        "HTTP/1.1 {status}\r\nContent-Type: {typ}\r\nContent-Length: {}\r\nConnection: close\r\nContent-Security-Policy: {csp}\r\nX-Content-Type-Options: nosniff\r\nX-Frame-Options: DENY\r\nReferrer-Policy: no-referrer\r\nCache-Control: no-cache\r\nVary: Accept-Encoding\r\nETag: {tag}\r\n{}\r\n",
        length,
        if gzip {
            "Content-Encoding: gzip\r\n"
        } else {
            ""
        }
    )?;
    if method != "HEAD" && !matches {
        file.seek(SeekFrom::Start(0))?;
        io::copy(&mut file.take(length), out)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    #[test]
    fn bundle_files_are_revalidated_and_confined() {
        let root = crate::testing::TempDir::new("console", "web-files");
        std::fs::write(root.join("index.html"), "first").unwrap();
        std::fs::write(root.join("index.html.gz"), "packed").unwrap();
        std::fs::write(root.join("code.wasm"), "wasm").unwrap();
        std::fs::write(root.join("start.js"), "script").unwrap();
        std::fs::write(root.join("js"), "extensionless").unwrap();
        std::fs::write(root.join("font.ttf"), "font").unwrap();
        std::fs::write(root.join("data.bin"), "data").unwrap();
        std::fs::create_dir(root.join("nested")).unwrap();
        symlink("/etc/passwd", root.join("link")).unwrap();
        symlink("/etc", root.join("nested/link")).unwrap();
        let call = |path: &str, encoding: &str, condition: &str| {
            let mut answer = Vec::new();
            serve(&mut answer, &root, "GET", path, encoding, condition).unwrap();
            String::from_utf8(answer).unwrap()
        };
        let first = call("/app/", "gzip", "");
        assert!(first.contains("Content-Encoding: gzip\r\n"));
        assert!(first.contains("script-src 'self' 'wasm-unsafe-eval'"));
        assert!(first.ends_with("packed"));
        let tag = first
            .lines()
            .find_map(|line| line.strip_prefix("ETag: "))
            .unwrap();
        let not_modified = call("/app/", "gzip", tag);
        assert!(not_modified.starts_with("HTTP/1.1 304"));
        assert!(not_modified.contains("Content-Length: 6\r\n"));
        assert!(not_modified.ends_with("\r\n\r\n"));
        let plain = call("/app/", "gzip;q=0", "");
        assert!(!plain.contains("Content-Encoding: gzip"));
        assert!(call("/app/", "*", "").contains("Content-Encoding: gzip"));
        assert!(!call("/app/", "gzip;q=0, *;q=1", "").contains("Content-Encoding: gzip"));
        assert!(plain.ends_with("first"));
        assert!(plain.contains("Content-Type: text/html"));
        assert!(call("/app/start.js", "", "").contains("Content-Type: text/javascript"));
        assert!(call("/app/js", "", "").contains("Content-Type: application/octet-stream"));
        assert!(call("/app/font.ttf", "", "").contains("Content-Type: font/ttf"));
        assert!(call("/app/data.bin", "", "").contains("Content-Type: application/octet-stream"));
        assert!(call("/app/code.wasm", "", "").contains("Content-Type: application/wasm"));
        std::fs::write(root.join("index.html.gz"), "changed").unwrap();
        assert!(call("/app/", "gzip", tag).starts_with("HTTP/1.1 200"));
        for path in [
            "/app/link",
            "/app/nested/link/passwd",
            "/app/../index.html",
            "/app/%2e%2e/index.html",
            "/app//etc/passwd",
        ] {
            assert!(call(path, "", "").starts_with("HTTP/1.1 404"), "{path}");
        }
        std::fs::remove_file(root.join("index.html")).unwrap();
        assert!(call("/app/", "", "").ends_with("The web app is not installed on this Yard.\n"));
    }
}
