//! Delivery side of the notification outbox.

use rusqlite::{OptionalExtension, params};

use crate::store::{Store, StoreError};

/// A notification taken for sending. Not `Debug`: the payload quotes the mail.
#[derive(Clone)]
pub struct ClaimedNotification {
    pub id: i64,
    pub payload_text: String,
    /// Tries that failed without reaching Telegram.
    pub attempts: u32,
    pub created_at: i64,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct NotificationCounts {
    pub pending: usize,
    pub failed: usize,
    pub unknown: usize,
}

impl Store {
    /// Takes the oldest due notification and records that it is being sent, before any
    /// request goes out.
    pub fn claim_notification(
        &self,
        now_ms: i64,
    ) -> Result<Option<ClaimedNotification>, StoreError> {
        Ok(self
            .writer_conn()
            .query_row(
                r#"UPDATE notify_outbox SET state = 'sending', updated_at = ?1
                   WHERE id = (SELECT id FROM notify_outbox
                               WHERE state = 'pending' AND next_attempt_at <= ?1
                               ORDER BY created_at, id LIMIT 1)
                   RETURNING id, payload_text, attempts, created_at"#,
                params![now_ms],
                |r| {
                    Ok(ClaimedNotification {
                        id: r.get(0)?,
                        payload_text: r.get(1)?,
                        attempts: r.get(2)?,
                        created_at: r.get(3)?,
                    })
                },
            )
            .optional()?)
    }

    fn close_notification(
        &self,
        id: i64,
        state: &str,
        telegram_message_id: Option<i64>,
        error_code: Option<&str>,
        now_ms: i64,
    ) -> Result<(), StoreError> {
        self.writer_conn().execute(
            r#"UPDATE notify_outbox
               SET state = ?2, telegram_message_id = ?3, error_code = ?4, updated_at = ?5
               WHERE id = ?1"#,
            params![id, state, telegram_message_id, error_code, now_ms],
        )?;
        Ok(())
    }

    pub fn notification_sent(
        &self,
        id: i64,
        telegram_message_id: i64,
        now_ms: i64,
    ) -> Result<(), StoreError> {
        self.close_notification(id, "sent", Some(telegram_message_id), None, now_ms)
    }

    pub fn notification_failed(
        &self,
        id: i64,
        error_code: &str,
        now_ms: i64,
    ) -> Result<(), StoreError> {
        self.close_notification(id, "failed", None, Some(error_code), now_ms)
    }

    /// The request may or may not have arrived: only the user may send it again.
    pub fn notification_unknown(
        &self,
        id: i64,
        error_code: &str,
        now_ms: i64,
    ) -> Result<(), StoreError> {
        self.close_notification(id, "unknown", None, Some(error_code), now_ms)
    }

    /// Puts a notification Telegram did not accept back in the queue.
    pub fn notification_retry(
        &self,
        id: i64,
        attempts: u32,
        next_attempt_at: i64,
        error_code: &str,
        now_ms: i64,
    ) -> Result<(), StoreError> {
        self.writer_conn().execute(
            r#"UPDATE notify_outbox
               SET state = 'pending', attempts = ?2, next_attempt_at = ?3,
                   error_code = ?4, updated_at = ?5
               WHERE id = ?1"#,
            params![id, attempts, next_attempt_at, error_code, now_ms],
        )?;
        Ok(())
    }

    /// Rows left in `sending` by a closed app have an unknown outcome.
    pub fn recover_sending_notifications(&self, now_ms: i64) -> Result<usize, StoreError> {
        Ok(self.writer_conn().execute(
            r#"UPDATE notify_outbox
               SET state = 'unknown', error_code = 'interrupted', updated_at = ?1
               WHERE state = 'sending'"#,
            params![now_ms],
        )?)
    }

    /// The user asked to send a failed or unknown notification again.
    pub fn resend_notification(&self, id: i64, now_ms: i64) -> Result<bool, StoreError> {
        let n = self.writer_conn().execute(
            r#"UPDATE notify_outbox
               SET state = 'pending', attempts = 0, next_attempt_at = 0, error_code = NULL,
                   created_at = ?2, updated_at = ?2
               WHERE id = ?1 AND state IN ('failed','unknown')"#,
            params![id, now_ms],
        )?;
        Ok(n > 0)
    }

    pub fn notification_counts(&self) -> Result<NotificationCounts, StoreError> {
        let conn = self.reader_conn();
        let mut stmt = conn.prepare("SELECT state, COUNT(*) FROM notify_outbox GROUP BY state")?;
        let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))?;
        let mut counts = NotificationCounts::default();
        for row in rows {
            let (state, n) = row?;
            let n = n.max(0) as usize;
            match state.as_str() {
                "pending" | "sending" => counts.pending += n,
                "failed" => counts.failed += n,
                "unknown" => counts.unknown += n,
                _ => {}
            }
        }
        Ok(counts)
    }
}
