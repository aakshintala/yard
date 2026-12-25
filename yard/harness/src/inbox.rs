//! Messages for a running session (yard/docs/design/harness.md section 2).
//!
//! A message is accepted until the run is found with nothing waiting at a
//! turn's end; then the inbox closes in the same step and every later one is
//! answered `ended`. While an attempt holds a live channel (Claude Code's
//! standard input), a message is written to it and its sender waits until
//! the stream shows the model was given it (`sent`), or the attempt ends
//! first (`held`). With no channel a message is `held` at once. A held
//! message is given in one more turn of the session before the run's end,
//! except one that starts with [`NO_MORE_TURN`]: it is written to a live
//! channel like any other, without the mark, but answered `held` and dropped
//! when the model was not given it, its sender giving it to a later run
//! (roles.md section 10, "Boundaries").
//!
//! A channel is written by a thread of its own, from a queue, so the inbox's
//! lock is never held across a write that can block (a full pipe) and the
//! stream's reader and the watchdog never wait on one.

use crate::Sent;
use std::sync::mpsc;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

/// Before a message's text: the run is owed no further turn for it.
pub const NO_MORE_TURN: char = '\u{1e}';

/// Writes one message to the live channel.
pub(crate) type Channel = Box<dyn FnMut(&str) -> std::io::Result<()> + Send>;

struct Message {
    id: u64,
    text: String,
    /// Whether it may be given in one more turn when not given mid-run.
    again: bool,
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
    /// The queue of the live channel's writer thread.
    queue: Option<mpsc::Sender<(u64, String)>>,
    next: u64,
}

impl State {
    fn message(&mut self, text: &str, reply: Option<mpsc::Sender<Sent>>) -> Message {
        self.next += 1;
        let marked = text.strip_prefix(NO_MORE_TURN);
        Message {
            id: self.next,
            text: marked.unwrap_or(text).to_string(),
            again: marked.is_none(),
            reply,
        }
    }

    /// Queue `message` to the live channel and keep it as written; the
    /// message back when there is no live channel.
    fn write(&mut self, message: Message) -> Result<(), Message> {
        let Some(queue) = &self.queue else {
            return Err(message);
        };
        if queue.send((message.id, message.text.clone())).is_err() {
            return Err(message);
        }
        self.written.push(message);
        Ok(())
    }

    /// Keep `message` to be given at a turn's end, in the order it was
    /// accepted: a write can fail after a later message was held. One owed
    /// no further turn is answered and dropped.
    fn hold(&mut self, mut message: Message) {
        if !message.again {
            message.answer(Sent::Held);
            return;
        }
        let at = self.waiting.partition_point(|m| m.id < message.id);
        self.waiting.insert(at, message);
    }

    /// Queue what waits to the live channel, in order.
    fn flush(&mut self) {
        if self.queue.is_none() {
            return;
        }
        for message in std::mem::take(&mut self.waiting) {
            if let Err(message) = self.write(message) {
                self.hold(message);
            }
        }
    }
}

#[derive(Default)]
pub(crate) struct Inbox {
    state: Mutex<State>,
}

impl Inbox {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Accept `text` now, in the order of the calls, and give the receiver
    /// its answer comes on.
    pub(crate) fn submit(&self, text: &str) -> mpsc::Receiver<Sent> {
        let (reply, answer) = mpsc::channel();
        let mut state = self.lock();
        if state.closed {
            let _ = reply.send(Sent::Ended);
            return answer;
        }
        let message = state.message(text, Some(reply));
        if let Err(mut message) = state.write(message) {
            // No channel: given at the turn's end.
            message.answer(Sent::Held);
            state.hold(message);
        }
        answer
    }

    /// Accept `text`, and block until it can be answered.
    pub(crate) fn send(&self, text: &str) -> Sent {
        self.submit(text).recv().unwrap_or(Sent::Ended)
    }

    /// An attempt's live channel. Anything waiting is queued to it now and
    /// read in a further turn of that attempt; its senders have their answer.
    pub(crate) fn attach(self: &Arc<Self>, mut channel: Channel) {
        let (queue, queued) = mpsc::channel::<(u64, String)>();
        let inbox = Arc::downgrade(self);
        std::thread::spawn(move || {
            while let Ok((id, text)) = queued.recv() {
                if channel(&text).is_err()
                    && let Some(inbox) = inbox.upgrade()
                {
                    inbox.unwritten(id);
                }
            }
        });
        let mut state = self.lock();
        state.queue = Some(queue);
        state.flush();
    }

    /// A write to the channel failed: the message is held, in its place.
    fn unwritten(&self, id: u64) {
        let mut state = self.lock();
        if let Some(at) = state.written.iter().position(|m| m.id == id) {
            let mut message = state.written.remove(at);
            message.answer(Sent::Held);
            state.hold(message);
        }
    }

    /// The stream showed the model was given `text`. True when that
    /// confirmed a message sent to the run, as against the run's own prompt.
    pub(crate) fn given(&self, text: &str) -> bool {
        let mut state = self.lock();
        let at = state.written.iter().position(|m| m.text == text);
        let Some(at) = at else {
            return false;
        };
        let mut message = state.written.remove(at);
        message.answer(Sent::Sent);
        true
    }

    /// A turn ended. A marked message not seen to be read is answered `held`
    /// and dropped: it keeps no channel open. True while another written
    /// message is unread: the channel
    /// stays open and the harness reads it in a further turn. Otherwise the
    /// channel is dropped, so the attempt can end, and with nothing waiting
    /// the inbox closes in the same step, unless the turn failed in a way
    /// the run resumes from (`resumes`): the same inbox serves the resumed
    /// attempt.
    pub(crate) fn turn_ended(&self, resumes: bool) -> bool {
        let mut state = self.lock();
        state.flush();
        state.written.retain_mut(|message| {
            if !message.again {
                message.answer(Sent::Held);
            }
            message.again
        });
        if !state.written.is_empty() {
            return true;
        }
        state.queue = None;
        state.closed = state.waiting.is_empty() && !resumes;
        false
    }

    /// The attempt is over: its channel goes, and a message it was not seen
    /// to read is held for the next turn.
    pub(crate) fn detach(&self) {
        let mut state = self.lock();
        state.queue = None;
        let written = std::mem::take(&mut state.written);
        for mut message in written {
            message.answer(Sent::Held);
            state.hold(message);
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
        let mut messages = std::mem::take(&mut state.written);
        messages.append(&mut state.waiting);
        messages.retain_mut(|m| {
            if !m.again {
                m.answer(Sent::Held);
            }
            m.again
        });
        if messages.is_empty() {
            state.closed = true;
            return None;
        }
        messages.sort_by_key(|m| m.id);
        let mut taken: Vec<String> = Vec::new();
        for mut message in messages {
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
        state.queue = None;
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
    fn a_marked_message_is_written_without_its_mark_and_costs_no_further_turn() {
        let marked = format!("{NO_MORE_TURN}a");
        let inbox = Arc::new(Inbox::default());
        assert_eq!(inbox.send(&marked), Sent::Held);
        assert_eq!(inbox.take_waiting(), None);

        let inbox = Arc::new(Inbox::default());
        let (wrote, written) = mpsc::channel::<String>();
        inbox.attach(Box::new(move |t| {
            wrote.send(t.to_string()).unwrap();
            Ok(())
        }));
        let answer = inbox.submit(&marked);
        assert_eq!(written.recv().unwrap(), "a");
        inbox.detach();
        assert_eq!(answer.recv().unwrap(), Sent::Held);
        assert_eq!(inbox.take_waiting(), None);
    }

    /// A turn that ends before a marked message is seen read gives it no
    /// further one: it is `held`, and the channel goes. A message beside it
    /// without the mark still keeps the channel open.
    #[test]
    fn a_marked_message_unread_at_a_turns_end_keeps_no_channel_open() {
        let marked = format!("{NO_MORE_TURN}a");
        let inbox = Arc::new(Inbox::default());
        inbox.attach(Box::new(|_| Ok(())));
        let answer = inbox.submit(&marked);
        assert!(!inbox.turn_ended(false));
        assert_eq!(answer.try_recv(), Ok(Sent::Held));
        assert_eq!(inbox.submit("late").recv().unwrap(), Sent::Ended);

        let inbox = Arc::new(Inbox::default());
        inbox.attach(Box::new(|_| Ok(())));
        let answer = inbox.submit(&marked);
        let plain = inbox.submit("b");
        assert!(inbox.turn_ended(false));
        assert_eq!(answer.try_recv(), Ok(Sent::Held));
        assert!(plain.try_recv().is_err());
        inbox.detach();
        assert_eq!(inbox.take_waiting(), Some(vec!["b".to_string()]));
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
            inbox.turn_ended(false),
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

    /// A write that blocks (a full pipe) holds nothing the stream's reader
    /// or an acknowledgement needs: both return while it blocks.
    #[test]
    fn a_blocked_write_holds_no_lock_the_reader_or_an_acknowledgement_needs() {
        let inbox = Arc::new(Inbox::default());
        let (started, write_began) = mpsc::channel::<()>();
        let (release, released) = mpsc::channel::<()>();
        let released = Mutex::new(released);
        inbox.attach(Box::new(move |_| {
            started.send(()).unwrap();
            let _ = released.lock().unwrap().recv();
            Ok(())
        }));
        let sender = {
            let inbox = Arc::clone(&inbox);
            std::thread::spawn(move || inbox.send("big"))
        };
        write_began.recv().unwrap();
        let (done, finished) = mpsc::channel();
        let reader = {
            let inbox = Arc::clone(&inbox);
            std::thread::spawn(move || {
                inbox.given("other");
                done.send(inbox.turn_ended(false)).unwrap();
            })
        };
        let kept_open = finished.recv_timeout(std::time::Duration::from_secs(20));
        release.send(()).unwrap();
        assert_eq!(
            kept_open,
            Ok(true),
            "the unread message keeps the channel open"
        );
        reader.join().unwrap();
        inbox.given("big");
        assert_eq!(sender.join().unwrap(), Sent::Sent);
    }

    /// A failed write holds the message, and two messages that fail keep
    /// their order.
    #[test]
    fn messages_whose_write_failed_are_held_in_order() {
        let inbox = Arc::new(Inbox::default());
        inbox.attach(Box::new(|_| Err(std::io::ErrorKind::BrokenPipe.into())));
        assert_eq!(inbox.send("one"), Sent::Held);
        assert_eq!(inbox.send("two"), Sent::Held);
        assert_eq!(
            inbox.take_waiting(),
            Some(vec!["one".to_string(), "two".to_string()])
        );
    }

    /// A message written but not seen read, then one whose write failed:
    /// the next turn is given them in the order they were sent.
    #[test]
    fn mixed_written_then_failed_keeps_order() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let inbox = Arc::new(Inbox::default());
        let writes = Arc::new(AtomicUsize::new(0));
        let counted = Arc::clone(&writes);
        inbox.attach(Box::new(move |_| {
            if counted.fetch_add(1, Ordering::SeqCst) == 0 {
                Ok(())
            } else {
                Err(std::io::ErrorKind::BrokenPipe.into())
            }
        }));
        let _one = inbox.submit("one");
        while writes.load(Ordering::SeqCst) < 1 {
            std::thread::yield_now();
        }
        assert_eq!(inbox.submit("two").recv().unwrap(), Sent::Held);
        inbox.detach();
        assert_eq!(
            inbox.take_waiting(),
            Some(vec!["one".to_string(), "two".to_string()])
        );
    }

    /// The same mixed outcome, but the retry attaches a new channel before
    /// anything takes the waiting messages: they are written in the order
    /// they were sent.
    #[test]
    fn mixed_written_then_failed_is_written_in_order_to_the_next_channel() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let inbox = Arc::new(Inbox::default());
        let writes = Arc::new(AtomicUsize::new(0));
        let counted = Arc::clone(&writes);
        inbox.attach(Box::new(move |_| {
            if counted.fetch_add(1, Ordering::SeqCst) == 0 {
                Ok(())
            } else {
                Err(std::io::ErrorKind::BrokenPipe.into())
            }
        }));
        let _one = inbox.submit("one");
        while writes.load(Ordering::SeqCst) < 1 {
            std::thread::yield_now();
        }
        assert_eq!(inbox.submit("two").recv().unwrap(), Sent::Held);
        inbox.detach();
        let lines = Arc::new(Mutex::new(Vec::<String>::new()));
        let kept = Arc::clone(&lines);
        inbox.attach(Box::new(move |t| {
            kept.lock().unwrap().push(t.to_string());
            Ok(())
        }));
        while lines.lock().unwrap().len() < 2 {
            std::thread::yield_now();
        }
        assert_eq!(*lines.lock().unwrap(), vec!["one", "two"]);
    }

    /// A turn that failed in a way the run resumes from leaves the inbox
    /// open for the resumed attempt.
    #[test]
    fn a_turn_the_run_resumes_from_does_not_close_the_inbox() {
        let inbox = Arc::new(Inbox::default());
        inbox.attach(Box::new(|_| Ok(())));
        assert!(!inbox.turn_ended(true));
        inbox.detach();
        let sender = {
            let inbox = Arc::clone(&inbox);
            std::thread::spawn(move || inbox.send("during the retry"))
        };
        assert_eq!(sender.join().unwrap(), Sent::Held);
        assert_eq!(
            inbox.take_waiting(),
            Some(vec!["during the retry".to_string()])
        );
        let closed = Inbox::default();
        assert!(!closed.turn_ended(false));
        assert_eq!(closed.send("after"), Sent::Ended);
    }
}
