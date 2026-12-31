//! Doctor checks for role runners and their update-helper coverage.

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::time::Duration;

use super::Check;
use crate::config::Config;
use crate::worker::protocol::Message;

pub(super) fn cannot(name: String, why: impl std::fmt::Display) -> Check {
    Check {
        note: Some(format!("cannot check: {why}")),
        ..Check::new(name, Ok(()))
    }
}

pub(super) fn connect(path: &Path) -> std::io::Result<UnixStream> {
    let stream = UnixStream::connect(path)?;
    stream.set_read_timeout(Some(Duration::from_secs(2)))?;
    stream.set_write_timeout(Some(Duration::from_secs(2)))?;
    Ok(stream)
}

pub(super) fn daemon_build(path: &Path) -> Result<String, String> {
    let mut stream = connect(path).map_err(|e| e.to_string())?;
    stream
        .write_all(b"{\"build\":true}\n")
        .map_err(|e| e.to_string())?;
    let mut line = String::new();
    BufReader::new(stream)
        .read_line(&mut line)
        .map_err(|e| e.to_string())?;
    let value: serde_json::Value = serde_json::from_str(&line).map_err(|e| e.to_string())?;
    value["build"]
        .as_str()
        .filter(|s| !s.is_empty() && *s != "unknown")
        .map(str::to_owned)
        .ok_or_else(|| "yardd did not report its build".to_string())
}

pub(super) fn runner_build(mut stream: UnixStream) -> Result<String, String> {
    stream
        .write_all(Message::Build { id: 1 }.line().as_bytes())
        .map_err(|e| e.to_string())?;
    let mut reader = BufReader::new(stream);
    loop {
        match crate::worker::read(&mut reader).map_err(|e| e.to_string())? {
            Some(Message::Reply { id: 1, ok }) => {
                return ok
                    .as_str()
                    .filter(|s| !s.is_empty() && *s != "unknown")
                    .map(str::to_owned)
                    .ok_or_else(|| "runner did not report its build".to_string());
            }
            Some(Message::Error { id: 1, error }) => return Err(error.message),
            Some(_) => continue,
            None => return Err("runner closed the connection without a build".to_string()),
        }
    }
}

/// `mac` names each runner's service as launchd does.
pub(super) fn checks(config: &Config, helper: &Path, mac: bool) -> Vec<Check> {
    let roles: Vec<_> = config
        .roles
        .iter()
        .flatten()
        .filter(|(_, role)| role.account.is_some())
        .collect();
    if roles.is_empty() {
        return Vec::new();
    }
    let services = std::fs::read_to_string(helper)
        .map_err(|e| e.to_string())
        .and_then(|text| {
            let value: serde_json::Value =
                serde_json::from_str(&text).map_err(|e| e.to_string())?;
            let list = value
                .get("services")
                .and_then(|v| v.as_array())
                .ok_or("services is not a list")?;
            list.iter()
                .map(|v| {
                    v.as_str()
                        .map(str::to_owned)
                        .ok_or_else(|| "services contains a non-string".to_string())
                })
                .collect::<Result<Vec<_>, _>>()
        });
    let daemon = daemon_build(&config.service.socket);
    let mut checks = Vec::new();
    for (role, setting) in roles {
        let unit = match mac {
            true => format!("dev.yard.role.{role}"),
            false => format!("yard-role-runner@{role}.service"),
        };
        let label = format!("role runner {unit}");
        let service_label = format!("{label} in update helper services");
        checks.push(match &services {
            Ok(services) if services.contains(&unit) => Check::new(service_label, Ok(())),
            Ok(_) => Check::new(
                service_label,
                Err(format!("missing from {}", helper.display())),
            ),
            Err(error) => cannot(service_label, format!("{}: {error}", helper.display())),
        });
        let Some(socket) = setting.runner_socket() else {
            continue;
        };
        match connect(&socket) {
            Ok(stream) => match (runner_build(stream), &daemon) {
                (Ok(build), Ok(daemon)) if build == *daemon => {
                    checks.push(Check::new(label, Ok(())))
                }
                (Ok(build), Ok(daemon)) => checks.push(Check::new(
                    label,
                    Err(format!("build {build} differs from yardd's {daemon}")),
                )),
                (Err(error), _) => {
                    checks.push(cannot(label, format!("{}: {error}", socket.display())))
                }
                (_, Err(error)) => checks.push(cannot(label, format!("yardd build: {error}"))),
            },
            Err(error)
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::NotFound | std::io::ErrorKind::ConnectionRefused
                ) =>
            {
                checks.push(Check::new(
                    label,
                    Err(format!("{} is missing or down: {error}", socket.display())),
                ))
            }
            Err(error) => checks.push(cannot(label, format!("{}: {error}", socket.display()))),
        }
    }
    checks
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::net::UnixListener;
    use std::thread;

    fn answer(path: &Path, text: &'static str) -> thread::JoinHandle<()> {
        let listener = UnixListener::bind(path).unwrap();
        thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(stream);
            let mut request = String::new();
            reader.read_line(&mut request).unwrap();
            reader.get_mut().write_all(text.as_bytes()).unwrap();
        })
    }

    #[test]
    fn running_runner_answers_with_its_build() {
        let dir = crate::worker::tests::temp_dir("doctor-role-build");
        let config = crate::worker::tests::worker_config(dir.as_ref(), "127.0.0.1:1", "t");
        crate::worker::tests::runner_for(&config);
        let stream = connect(&config.runner).unwrap();
        let build = runner_build(stream);
        if crate::worker::protocol::BUILD == "unknown" {
            assert!(build.is_err());
        } else {
            assert_eq!(build.unwrap(), crate::worker::protocol::BUILD);
        }
    }

    #[test]
    fn reports_runner_faults_and_unreadable_helper() {
        let dir = crate::cli::doctor::tests::temp_dir("role-checks");
        let config_path = crate::cli::doctor::tests::install(&dir);
        let mut config = Config::load(&config_path).unwrap();
        let socket = dir.join("r.sock");
        let daemon = dir.join("d.sock");
        let helper = dir.join("update.json");
        config.service.socket = daemon.clone();
        let role = crate::config::Role {
            account: Some("yard-role-fiber".into()),
            runner: Some(socket.clone()),
            ..Default::default()
        };
        config.roles = Some([("fiber".into(), role)].into());
        std::fs::write(
            &helper,
            r#"{"services":["yard-role-runner@fiber.service"]}"#,
        )
        .unwrap();

        // No runner, then an installed socket whose listener has stopped.
        for down in [false, true] {
            let held = if down {
                let listener = UnixListener::bind(&socket).unwrap();
                let clone = listener.try_clone().unwrap();
                let held = thread::spawn(move || {
                    let _ = clone.accept();
                });
                drop(listener);
                // A forked child can briefly retain the listener after the original is dropped.
                let deadline = std::time::Instant::now() + Duration::from_secs(5);
                loop {
                    match UnixStream::connect(&socket) {
                        Err(error) if error.kind() == std::io::ErrorKind::ConnectionRefused => {
                            break;
                        }
                        Err(error) => panic!("unexpected socket error: {error}"),
                        Ok(stream) => drop(stream),
                    }
                    assert!(std::time::Instant::now() < deadline, "listener stayed open");
                    thread::sleep(Duration::from_millis(10));
                }
                Some(held)
            } else {
                None
            };
            let server = answer(&daemon, "{\"build\":\"123456789abc\"}\n");
            let found = checks(&config, &helper, false);
            if let Some(held) = held {
                held.join().unwrap();
            }
            server.join().unwrap();
            std::fs::remove_file(&daemon).unwrap();
            let failure = super::super::failures(&found).unwrap();
            assert!(
                failure.contains("yard-role-runner@fiber.service"),
                "{failure}"
            );
            assert!(failure.contains("missing or down"), "{failure}");
            if down {
                std::fs::remove_file(&socket).unwrap();
            }
        }

        // A running runner of a different build is a failure.
        let server = answer(&daemon, "{\"build\":\"123456789abc\"}\n");
        let runner = answer(
            &socket,
            "{\"type\":\"reply\",\"id\":1,\"ok\":\"abcdef012345\"}\n",
        );
        let found = checks(&config, &helper, false);
        server.join().unwrap();
        runner.join().unwrap();
        std::fs::remove_file(&daemon).unwrap();
        std::fs::remove_file(&socket).unwrap();
        let failure = super::super::failures(&found).unwrap();
        assert!(
            failure.contains("yard-role-runner@fiber.service")
                && failure.contains("abcdef012345")
                && failure.contains("123456789abc"),
            "{failure}"
        );

        // Matching builds, but omitted from the helper's services.
        std::fs::write(&helper, r#"{"services":[]}"#).unwrap();
        let server = answer(&daemon, "{\"build\":\"123456789abc\"}\n");
        let runner = answer(
            &socket,
            "{\"type\":\"reply\",\"id\":1,\"ok\":\"123456789abc\"}\n",
        );
        let found = checks(&config, &helper, false);
        server.join().unwrap();
        runner.join().unwrap();
        std::fs::remove_file(&daemon).unwrap();
        std::fs::remove_file(&socket).unwrap();
        let failure = super::super::failures(&found).unwrap();
        assert!(
            failure.contains("yard-role-runner@fiber.service") && failure.contains("missing from"),
            "{failure}"
        );

        // Missing or unreadable helper config must not be reported as healthy.
        std::fs::remove_file(&helper).unwrap();
        let server = answer(&daemon, "{\"build\":\"123456789abc\"}\n");
        let runner = answer(
            &socket,
            "{\"type\":\"reply\",\"id\":1,\"ok\":\"123456789abc\"}\n",
        );
        let found = checks(&config, &helper, false);
        server.join().unwrap();
        runner.join().unwrap();
        assert!(super::super::failures(&found).is_none());
        assert!(found.iter().any(|c| {
            c.name.contains("yard-role-runner@fiber.service")
                && c.note
                    .as_deref()
                    .is_some_and(|n| n.contains("cannot check"))
        }));
        let _ = std::fs::remove_dir_all(dir);
    }
}
