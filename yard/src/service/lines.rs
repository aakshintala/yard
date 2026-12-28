//! Reading one line from a peer yardd does not trust: at most so many bytes,
//! and by a deadline for the whole line, not for each read.

use std::io::{self, BufRead, ErrorKind, Read};
use std::net::TcpStream;
use std::os::unix::net::UnixStream;
use std::time::{Duration, Instant};

/// One line of at most `max` bytes, newline included. A longer line is an
/// error after `max` bytes are read, so a peer cannot make yardd buffer
/// more. An empty string is the end of the stream.
pub(crate) fn read_line_max(reader: &mut impl BufRead, max: u64) -> io::Result<String> {
    let mut line = String::new();
    let read = reader.take(max).read_line(&mut line)?;
    if read as u64 >= max && !line.ends_with('\n') {
        return Err(io::Error::new(
            ErrorKind::InvalidData,
            format!("a line over {max} bytes"),
        ));
    }
    Ok(line)
}

/// A socket whose read timeout can be set.
pub(crate) trait Timeout {
    fn set_read_timeout(&self, timeout: Option<Duration>) -> io::Result<()>;
}

impl Timeout for TcpStream {
    fn set_read_timeout(&self, timeout: Option<Duration>) -> io::Result<()> {
        TcpStream::set_read_timeout(self, timeout)
    }
}

impl Timeout for UnixStream {
    fn set_read_timeout(&self, timeout: Option<Duration>) -> io::Result<()> {
        UnixStream::set_read_timeout(self, timeout)
    }
}

/// Reads from `stream` that fail with `TimedOut` once `until` has passed.
/// Each read waits only for the time left, so a peer that sends a byte at a
/// time cannot stretch a line past the deadline. `None` reads with the
/// socket's own timeout.
pub(crate) struct Deadline<'a, S> {
    pub(crate) stream: &'a S,
    pub(crate) until: Option<Instant>,
}

impl<S: Timeout> Read for Deadline<'_, S>
where
    for<'b> &'b S: Read,
{
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if let Some(until) = self.until {
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(ErrorKind::TimedOut.into());
            }
            self.stream.set_read_timeout(Some(left))?;
        }
        let mut stream = self.stream;
        stream.read(buf)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufReader, Write};

    #[test]
    fn a_line_up_to_the_limit_is_read_and_a_longer_one_is_refused() {
        let mut fits = BufReader::new(&b"abc\nde"[..]);
        assert_eq!(read_line_max(&mut fits, 4).unwrap(), "abc\n");
        assert_eq!(read_line_max(&mut fits, 4).unwrap(), "de");
        assert_eq!(read_line_max(&mut fits, 4).unwrap(), "");
        let mut long = BufReader::new(&b"abcde\n"[..]);
        let error = read_line_max(&mut long, 4).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::InvalidData);
    }

    #[test]
    fn a_peer_sending_a_byte_at_a_time_is_cut_off_at_the_deadline() {
        let (mut client, server) = UnixStream::pair().unwrap();
        let sender = std::thread::spawn(move || {
            for _ in 0..20 {
                if client.write_all(b"x").is_err() {
                    return;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
        });
        let started = Instant::now();
        let deadline = Deadline {
            stream: &server,
            until: Some(started + Duration::from_millis(300)),
        };
        let error = read_line_max(&mut BufReader::new(deadline), 1024).unwrap_err();
        // A read cut short by the socket's timeout says `WouldBlock`.
        assert!(
            matches!(error.kind(), ErrorKind::TimedOut | ErrorKind::WouldBlock),
            "{error}"
        );
        assert!(started.elapsed() < Duration::from_millis(900));
        drop(server);
        sender.join().unwrap();
    }
}
