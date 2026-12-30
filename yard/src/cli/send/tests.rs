//! A remote role with no yard config must reach its local relay, never TCP.
use super::*;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixListener;

#[test]
fn an_absolute_relay_url_works_without_a_service_config() {
    let dir = crate::testing::TempDir::new("relay", "cli");
    let path = dir.join("cli.sock");
    let listener = UnixListener::bind(&path).unwrap();
    let serving = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut line = String::new();
        BufReader::new(stream.try_clone().unwrap())
            .read_line(&mut line)
            .unwrap();
        let request: Request = serde_json::from_str(&line).unwrap();
        assert_eq!(request.token.as_deref(), Some("activation-secret"));
        assert_eq!(request.stdin, "attachment bytes");
        stream
            .write_all(
                b"{\"ok\":{\"value\":[],\"text\":\"No tickets\",\"code\":0,\"raw\":false}}\n",
            )
            .unwrap();
    });
    let request = Request {
        command: Command::Ticket {
            command: TicketCommand::Ready,
        },
        stdin: "attachment bytes".into(),
        token: Some("activation-secret".into()),
    };
    let answer = send_to(None, &request, Some(format!("unix://{}", path.display()))).unwrap();
    assert_eq!(answer.text, "No tickets");
    serving.join().unwrap();
    assert!(send_to(None, &request, Some("unix://relative.sock".into())).is_err());
}

#[test]
fn only_an_answer_of_yardds_clears_the_mark() {
    let dir = crate::testing::TempDir::new("reach", "cli");
    let waits = dir.join("slot-waits");
    note_reach(&waits, &Err(CliError::TimedOut("no answer in 1s".into())));
    assert!(reach::lost(&dir));
    // Refused before it was sent: it says nothing of yardd.
    note_reach(&waits, &Err(CliError::Usage("no token".into())));
    assert!(reach::lost(&dir));
    note_reach(&waits, &Ok(Response::Error("no such job".into())));
    assert!(!reach::lost(&dir));
}
