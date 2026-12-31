//! What the store does when the secret remover cannot be built: the write is
//! refused ([`StoreError::RemoverFailed`]) and the chief gets one alert
//! (descriptions.md, section 4). The alert is fixed text with nothing of a
//! caller in it, so it is the one post written without the remover. Edit it
//! for the alert's words and when it is written.

use rusqlite::{Connection, Transaction, TransactionBehavior, params};

use super::cards::{Card, key_line};
use super::posts::{OWNER, Post, PostKind};
use super::{Store, StoreError};
use crate::ports::PortError;
use crate::values::redact::RemoverFailed;

/// Finds the alert again, so that it is not repeated at every refused write.
const KEY: &str = "secret-remover-failed";

/// One alert is written at most this often while writes are refused.
const AGAIN_MS: i64 = 60 * 60 * 1_000;

/// A store transaction. When it ends, committed or rolled back, it writes
/// the alert a refused write in it asked for: inside the transaction the
/// alert would be rolled back with the write.
pub(super) struct StoreTx<'a> {
    store: &'a Store,
    tx: Option<Transaction<'a>>,
}

impl<'a> StoreTx<'a> {
    pub(super) fn begin(store: &'a Store) -> Result<StoreTx<'a>, StoreError> {
        let tx = Transaction::new_unchecked(&store.conn, TransactionBehavior::Immediate)?;
        Ok(StoreTx {
            store,
            tx: Some(tx),
        })
    }

    pub(super) fn commit(mut self) -> rusqlite::Result<()> {
        match self.tx.take() {
            Some(tx) => tx.commit(),
            None => Ok(()),
        }
    }
}

impl std::ops::Deref for StoreTx<'_> {
    type Target = Connection;

    fn deref(&self) -> &Connection {
        &self.store.conn
    }
}

impl Drop for StoreTx<'_> {
    fn drop(&mut self) {
        // Rolled back here unless it was committed.
        drop(self.tx.take());
        self.store.alert_remover_failed();
    }
}

impl Store {
    /// Ask for the chief's alert that the secret remover could not be built.
    /// It is written now, or once the open transaction has ended.
    pub(crate) fn remover_failed(&self) {
        self.remover_alert_due.set(true);
        self.alert_remover_failed();
    }

    /// `result` of a call to a job runner, with the chief alerted when it
    /// failed because the remover could not be built. The runner has no
    /// store, and may be on another host, so its message is what tells.
    pub(crate) fn heed_remover<T>(&self, result: Result<T, PortError>) -> Result<T, PortError> {
        if let Err(error) = &result
            && error.to_string().contains(&RemoverFailed.to_string())
        {
            self.remover_failed();
        }
        result
    }

    /// Write the alert when one is due and no transaction is open. One that
    /// cannot be written stays due, for the next transaction's end.
    fn alert_remover_failed(&self) {
        if !self.remover_alert_due.get() || !self.conn.is_autocommit() {
            return;
        }
        match self.write_remover_alert() {
            Ok(()) => self.remover_alert_due.set(false),
            Err(error) => eprintln!("yard: the secret remover's alert was not written: {error}"),
        }
    }

    fn write_remover_alert(&self) -> Result<(), StoreError> {
        let tx = Transaction::new_unchecked(&self.conn, TransactionBehavior::Immediate)?;
        let now = self.now();
        let line = key_line(KEY);
        let told: bool = self.conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM posts WHERE sender = 'yardd' AND kind = ?1
             AND at > ?2 AND substr(detail, -length(?3)) = ?3)",
            params![PostKind::Alert.word(), now.0 - AGAIN_MS, line],
            |row| row.get(0),
        )?;
        if told {
            return Ok(());
        }
        let card = Card {
            first: "Yard cannot remove secrets from text.".to_string(),
            means: "Posts, GitHub updates and job output are refused until it can.".to_string(),
            act: vec!["The chief finds why the secret remover cannot be built.".to_string()],
            evidence: vec!["Nothing was saved or sent uncleaned.".to_string()],
            ..Card::default()
        }
        .keyed(KEY);
        let to = self.chief.as_deref().unwrap_or(OWNER);
        self.insert_clean(
            Post {
                id: 0,
                at: now,
                sender: super::commitments::YARDD.to_string(),
                addressee: to.to_string(),
                kind: PostKind::Alert,
                ticket: None,
                reply_to: None,
                body: super::posts::headed(&card.first, &card.body()),
                revision: 1,
                edited: false,
                topic: None,
                tags: Vec::new(),
                fyi: Vec::new(),
                decision: None,
                detail: Some(card.stored_detail()),
                card: None,
                card_text: None,
                card_answer: None,
                turn: false,
            },
            true,
        )?;
        tx.commit()?;
        Ok(())
    }
}
