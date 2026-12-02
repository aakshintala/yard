//! The CLI's socket. One request per connection: a JSON line holding the
//! parsed command and its stdin, answered by one JSON line.

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::Path;
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use serde_json::json;

use super::{Lanes, Shared, holder};
use crate::cli::{CliError, Command, Output, execute_store, outcome};
use crate::config::Config;
use crate::ports::clock::Clock;
use crate::store::Store;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Request {
    pub command: Command,
    /// What the command reads from stdin: a ticket body given as `-`.
    pub stdin: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Response {
    Ok(Output),
    Error(String),
}

pub struct Server {
    pub config: Config,
    pub clock: Arc<dyn Clock>,
    pub lanes: Arc<dyn Lanes>,
    pub shared: Arc<Shared>,
}

impl Server {
    /// Answer connections until the listener fails, one thread each: a
    /// `yard run` can hold its connection for a whole pass.
    pub fn serve(self, listener: UnixListener) {
        let server = Arc::new(self);
        for stream in listener.incoming() {
            match stream {
                Ok(stream) => {
                    let server = server.clone();
                    std::thread::spawn(move || server.connection(stream));
                }
                Err(error) => eprintln!("yardd: accept: {error}"),
            }
        }
    }

    fn connection(&self, stream: UnixStream) {
        let mut line = String::new();
        let response = match BufReader::new(&stream).read_line(&mut line) {
            Ok(_) => match serde_json::from_str::<Request>(&line) {
                Ok(request) => self.answer(&request),
                Err(error) => Response::Error(format!("bad request: {error}")),
            },
            Err(error) => Response::Error(format!("reading the request: {error}")),
        };
        let mut stream = stream;
        let _ = serde_json::to_writer(&mut stream, &response);
        let _ = stream.write_all(b"\n");
    }

    /// Run one command and say how it went.
    pub fn answer(&self, request: &Request) -> Response {
        match self.execute(request) {
            Ok(output) => Response::Ok(output),
            Err(error) => Response::Error(error.to_string()),
        }
    }

    fn execute(&self, request: &Request) -> Result<Output, CliError> {
        let host = &self.config.service.host;
        match &request.command {
            Command::Run {
                ticket,
                host: asked,
                holder: as_holder,
            } => {
                if asked.as_ref().is_some_and(|asked| asked != host) {
                    return Err(CliError::Service(format!(
                        "yardd runs passes on {host}; run on another host with --direct"
                    )));
                }
                if as_holder
                    .as_ref()
                    .is_some_and(|as_holder| *as_holder != holder(host))
                {
                    return Err(CliError::Service(format!(
                        "yardd runs passes as {}; use another holder with --direct",
                        holder(host)
                    )));
                }
                outcome(&self.lanes.pass(*ticket, &self.shared)?)
            }
            Command::Pause => {
                self.shared.lock().paused = true;
                self.status()
            }
            Command::Resume => {
                self.shared.lock().paused = false;
                self.status()
            }
            Command::Status => self.status(),
            command => {
                let store = Store::open(&self.config.database, self.clock.clone())?;
                execute_store(command, &store, &mut request.stdin.as_bytes())
            }
        }
    }

    fn status(&self) -> Result<Output, CliError> {
        let state = self.shared.lock().clone();
        let slots = &self.shared.slots;
        let value = json!({
            "host": self.config.service.host,
            "paused": state.paused,
            "red": state.red,
            "running": state.running,
            "builds": {"in_use": slots.in_use(), "cap": slots.cap()},
        });
        let mut text = match state.paused {
            true => "launching: paused".to_string(),
            false => "launching: on".to_string(),
        };
        let list = |items: Vec<String>| match items.is_empty() {
            true => "none".to_string(),
            false => items.join(", "),
        };
        text += &format!("\nred main: {}", list(state.red.into_iter().collect()));
        let running = state.running.iter().map(ToString::to_string).collect();
        text += &format!("\nrunning: {}", list(running));
        text += &format!("\nbuilds: {} of {}", slots.in_use(), slots.cap());
        Ok(Output {
            value,
            text,
            code: 0,
        })
    }
}

/// Send one request to the `yardd` serving `socket` and return its answer.
pub fn ask(socket: &Path, request: &Request) -> Result<Output, CliError> {
    let unreachable = |error: std::io::Error| {
        CliError::Service(format!(
            "yardd is not answering on {}: {error}. Start yardd, or pass --direct \
             to open the database directly (tests and recovery only)",
            socket.display()
        ))
    };
    let mut stream = UnixStream::connect(socket).map_err(unreachable)?;
    serde_json::to_writer(&mut stream, request)?;
    stream.write_all(b"\n").map_err(unreachable)?;
    let mut line = String::new();
    BufReader::new(&stream)
        .read_line(&mut line)
        .map_err(unreachable)?;
    match serde_json::from_str(&line)? {
        Response::Ok(output) => Ok(output),
        Response::Error(error) => Err(CliError::Service(error)),
    }
}
