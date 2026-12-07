//! `yardd`'s own git (t-360): its credential helper is the real `yard`
//! binary, given the config `yardd` was started with. It asks `yardd` on the
//! socket, with no token, whatever `YARD_CONFIG`, `YARD_URL` or `[client]
//! url` hold, and git's answer is the App's token.

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixListener;
use std::path::PathBuf;
use std::process::{Command, Stdio};

use yard::ports::git::live::LiveGit;
use yard::service::server::{Request, Response};

#[test]
fn yardds_git_gets_the_apps_token_by_socket_with_client_url_set_and_yard_url_or_not() {
    for url in [None, Some("http://127.0.0.1:9")] {
        let dir = PathBuf::from("/tmp").join(format!(
            "credential-socket-{}-{}",
            std::process::id(),
            url.is_some()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("clones")).unwrap();
        // `[client] url` names an address nothing listens on: only the
        // socket can answer.
        let text = include_str!("../yard.example.toml").replacen(
            "[client]\n",
            "[client]\nurl = \"http://127.0.0.1:9\"\n",
            1,
        );
        std::fs::write(dir.join("yard.toml"), &text).unwrap();
        let config = yard::config::Config::parse(&text, &dir).unwrap();
        let listener = UnixListener::bind(&config.service.socket).unwrap();
        let peer = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut line = String::new();
            BufReader::new(&stream).read_line(&mut line).unwrap();
            let request: Request = serde_json::from_str(&line).unwrap();
            let output = serde_json::json!({
                "value": null, "text": "ghs_app", "code": 0, "raw": false
            });
            let answer = Response::Ok(serde_json::from_value(output).unwrap());
            serde_json::to_writer(&mut stream, &answer).unwrap();
            stream.write_all(b"\n").unwrap();
            request
        });

        let mut git = LiveGit::new(dir.join("clones"), dir.join("worktrees"));
        git.credential_config = Some(dir.join("yard.toml"));
        git.credential_socket = true;
        git.yard = Some(PathBuf::from(env!("CARGO_BIN_EXE_yard")));
        let mut fill = Command::new("git");
        fill.args(["credential", "fill"])
            .current_dir(&dir)
            .env_remove("YARD_CONFIG")
            .env_remove("YARD_TOKEN")
            .env("GIT_TERMINAL_PROMPT", "0")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped());
        match url {
            Some(url) => fill.env("YARD_URL", url),
            None => fill.env_remove("YARD_URL"),
        };
        for (name, value) in git.env().unwrap() {
            match value {
                Some(value) => fill.env(name, value),
                None => fill.env_remove(name),
            };
        }
        let mut fill = fill.spawn().unwrap();
        fill.stdin
            .take()
            .unwrap()
            .write_all(b"protocol=https\nhost=github.com\npath=example/widgets.git\n\n")
            .unwrap();
        let out = fill.wait_with_output().unwrap();
        let out = String::from_utf8_lossy(&out.stdout).into_owned();
        assert!(out.contains("password=ghs_app"), "{url:?}: {out}");
        let request = peer.join().unwrap();
        assert_eq!(request.token, None, "{url:?}");
        assert!(
            format!("{:?}", request.command).contains("GhToken"),
            "{:?}",
            request.command
        );
    }
}
