//! Messages for a running session (yard/docs/design/harness.md section 2).
//!
//! A message is accepted until the run is found with nothing waiting at a
//! turn's end; then the inbox closes in the same step and every later one is
//! answered `ended`. While an attempt holds a live channel (Claude Code's
//! standard input), a message is written to it and its sender waits until
//! the stream shows the model was given it (`sent`), or the attempt ends
//! first (`held`). With no channel a message is `held` at once. A held
//! message is given in one more turn of the session before the run's end.

use crate::Sent;
use std::sync::mpsc;
use std::sync::{Mutex, MutexGuard, PoisonError};

/// Writes one message to the live channel.
pub(crate) type Channel = Box<dyn FnMut(&str) -> std::io::Result<()> + Send>;

struct Message {
    text: String,
    /// The waiting sender, until it has its answer.
    reply: Option<mpsc::Sender<Sent>>,
}

impl Message {
    fn answer(&mut self, sent: Sent) {
        if let Some(reply) = self.reply.take() {
            let _ = reply.send(sent);
        }
    }
}

#[derive(Default)]
struct State {
    closed: bool,
    /// Accepted and not written to a channel: given at a turn's end.
    waiting: Vec<Message>,
    /// Written to the channel; the stream has not shown the model got them.
    written: Vec<Message>,
    channel: Option<Channel>,
}

#[derive(Default)]
pub(crate) struct Inbox {
    state: Mutex<State>,
}

impl Inbox {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Accept `text`, and block until it can be answered.
    pub(crate) fn send(&self, text: &str) -> Sent {
        let (reply, answer) = mpsc::channel();
        {
            let mut state = self.lock();
            if state.closed {
                return Sent::Ended;
            }
            let mut message = Message {
                text: text.to_string(),
                reply: Some(reply),
            };
            let written = state.channel.as_mut().is_some_and(|w| w(text).is_ok());
            if written {
                state.written.push(message);
            } else {
                // No channel, or it took no message now: given at the
                // turn's end.
                message.answer(Sent::Held);
                state.waiting.push(message);
            }
        }
        answer.recv().unwrap_or(Sent::Ended)
    }

    /// An attempt's live channel. Anything waiting is written to it now and
    /// read in a further turn of that attempt; its senders have their answer.
    pub(crate) fn attach(&self, mut channel: Channel) {
        let mut state = self.lock();
        let waiting = std::mem::take(&mut state.waiting);
        for message in waiting {
            if channel(&message.text).is_ok() {
                state.written.push(message);
            } else {
                state.waiting.push(message);
            }
        }
        state.channel = Some(channel);
    }

    /// The stream showed the model was given `text`.
    pub(crate) fn given(&self, text: &str) {
        let mut state = self.lock();
        let at = state.written.iter().position(|m| m.text == text);
        if let Some(at) = at {
            let mut message = state.written.remove(at);
            message.answer(Sent::Sent);
        }
    }

    /// A turn ended. True while a written message is unread: the channel
    /// stays open and the harness reads it in a further turn. Otherwise the
    /// channel is dropped, so the attempt can end, and with nothing waiting
    /// the inbox closes in the same step.
    pub(crate) fn turn_ended(&self) -> bool {
        let mut state = self.lock();
        let state = &mut *state;
        if let Some(channel) = state.channel.as_mut() {
            let waiting = std::mem::take(&mut state.waiting);
            for message in waiting {
                if channel(&message.text).is_ok() {
                    state.written.push(message);
                } else {
                    state.waiting.push(message);
                }
            }
        }
        if !state.written.is_empty() {
            return true;
        }
        state.channel = None;
        state.closed = state.waiting.is_empty();
        false
    }

    /// The attempt is over: its channel goes, and a message it was not seen
    /// to read is held for the next turn.
    pub(crate) fn detach(&self) {
        let mut state = self.lock();
        state.channel = None;
        let written = std::mem::take(&mut state.written);
        for mut message in written {
            message.answer(Sent::Held);
            state.waiting.push(message);
        }
    }

    /// The waiting messages, for one more turn; None when there are none,
    /// and the inbox closes in the same step.
    pub(crate) fn take_waiting(&self) -> Option<Vec<String>> {
        let mut state = self.lock();
        if state.waiting.is_empty() && state.written.is_empty() {
            state.closed = true;
            return None;
        }
        let mut taken: Vec<String> = Vec::new();
        let written = std::mem::take(&mut state.written);
        let waiting = std::mem::take(&mut state.waiting);
        for mut message in written.into_iter().chain(waiting) {
            message.answer(Sent::Held);
            taken.push(message.text);
        }
        Some(taken)
    }

    /// The run is over: nothing more is accepted, and a message not given is
    /// answered `ended`.
    pub(crate) fn close(&self) {
        let mut state = self.lock();
        state.closed = true;
        state.channel = None;
        let written = std::mem::take(&mut state.written);
        let waiting = std::mem::take(&mut state.waiting);
        for mut message in written.into_iter().chain(waiting) {
            message.answer(Sent::Ended);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[test]
    fn with_no_channel_a_message_is_held_and_taken_for_one_more_turn() {
        let inbox = Inbox::default();
        assert_eq!(inbox.send("a"), Sent::Held);
        assert_eq!(inbox.take_waiting(), Some(vec!["a".to_string()]));
        assert_eq!(inbox.take_waiting(), None);
        assert_eq!(inbox.send("b"), Sent::Ended);
    }

    #[test]
    fn a_written_message_is_sent_once_given_and_held_when_the_attempt_ends_first() {
        let inbox = Arc::new(Inbox::default());
        let lines = Arc::new(Mutex::new(Vec::<String>::new()));
        let kept = Arc::clone(&lines);
        inbox.attach(Box::new(move |t| {
            kept.lock().unwrap().push(t.to_string());
            Ok(())
        }));
        let sender = {
            let inbox = Arc::clone(&inbox);
            std::thread::spawn(move || inbox.send("one"))
        };
        while lines.lock().unwrap().is_empty() {
            std::thread::yield_now();
        }
        assert!(
            inbox.turn_ended(),
            "an unread message keeps the channel open"
        );
        inbox.given("one");
        assert_eq!(sender.join().unwrap(), Sent::Sent);

        let sender = {
            let inbox = Arc::clone(&inbox);
            std::thread::spawn(move || inbox.send("two"))
        };
        while lines.lock().unwrap().len() < 2 {
            std::thread::yield_now();
        }
        inbox.detach();
        assert_eq!(sender.join().unwrap(), Sent::Held);
        assert_eq!(inbox.take_waiting(), Some(vec!["two".to_string()]));
    }
}
