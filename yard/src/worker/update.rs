//! The worker's half of a deploy: it hands yardd's orders to the update
//! helper on its host and tells yardd what the helper answered
//! (docs/design/worker.md, section 9a).
//!
//! Holds: carrying out an order, asked for by a call or by the refusal of
//! this worker's build, and what a `register` says of the last one.
//!
//! Edit it for: How a worker uses its host's update helper.

use std::sync::PoisonError;

use super::protocol::{CallError, Message};
use super::{Worker, failed};
use crate::update_helper::{Answer, UNANSWERED, UpdateOrder};

impl Worker {
    /// The version this worker registers with.
    pub(super) fn version(&self) -> String {
        #[cfg(test)]
        return self
            .version
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        #[cfg(not(test))]
        super::protocol::VERSION.to_string()
    }

    /// Have the host's helper do `order`, one request after another, until
    /// it ends. It goes on from the helper's last answer, so an order given
    /// again, or one an earlier worker of this host was restarted in, is not
    /// begun anew.
    fn carry_out(&self, order: &UpdateOrder) -> Result<Answer, String> {
        if self.config.review {
            return Err("the review worker's build is not yardd's to change".to_string());
        }
        let _one = self.updating.lock().unwrap_or_else(PoisonError::into_inner);
        let helper = &self.config.helper;
        let run = || {
            let mut last = helper.answer().ok();
            while let Some((id, action)) = order.next(last.as_ref())? {
                last = Some(helper.ask(&id, &action)?);
            }
            last.ok_or_else(|| "the update helper gave no answer".to_string())
        };
        let done = run();
        *self
            .unanswered
            .lock()
            .unwrap_or_else(PoisonError::into_inner) =
            done.as_ref().err().map(|reason: &String| Answer {
                id: Some(order.id.clone()),
                action: None,
                commit: Some(order.commit.clone()),
                outcome: UNANSWERED.to_string(),
                reason: Some(reason.clone()),
                running: None,
                from: None,
                to: None,
            });
        done
    }

    /// What `register` says of the host's update helper.
    pub(super) fn last_update(&self) -> Option<Answer> {
        if self.config.review {
            return None;
        }
        self.unanswered
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
            .or_else(|| self.config.helper.answer().ok())
    }

    /// yardd's `update` call.
    pub(super) fn update_call(&self, id: u64, order: &UpdateOrder) -> Message {
        let done = self
            .carry_out(order)
            .and_then(|answer| serde_json::to_value(answer).map_err(|error| error.to_string()));
        match done {
            Ok(ok) => Message::Reply { id, ok },
            Err(error) => Message::Error {
                id,
                error: CallError::from_port(&failed(error)),
            },
        }
    }

    /// yardd refused this worker's build and named its own: install that.
    /// The next `register` tells yardd how it ended, unless the install
    /// restarted this worker on yardd's build.
    pub(super) fn update_as_refused(&self, order: &UpdateOrder) {
        eprintln!(
            "yard worker: yardd asks for build {} ({})",
            order.commit, order.id
        );
        match self.carry_out(order) {
            Ok(answer) => eprintln!(
                "yard worker: the update helper's answer is `{}`: {}",
                answer.outcome,
                answer.reason.as_deref().unwrap_or_default()
            ),
            Err(error) => eprintln!("yard worker: {error}"),
        }
    }
}
