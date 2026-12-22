//! Outgoing replies. Every state change is a single guarded `UPDATE`, which is
//! what keeps a message from being sent twice.

use outlook_core::{EmailAddress, OutgoingState, ReplyHeaders, ReplyMode};
use rusqlite::{Connection, OptionalExtension, Row, params};

use crate::store::{Store, StoreError};

/// The editable part of a draft.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DraftContent {
    pub mode: ReplyMode,
    pub to: Vec<EmailAddress>,
    pub cc: Vec<EmailAddress>,
    pub subject: String,
    pub body_text: String,
}

#[derive(Debug, Clone)]
pub struct NewOutgoing {
    pub account_id: i64,
    pub source_message_id: i64,
    pub source_remote_id: String,
    pub source_internet_id: String,
    pub content: DraftContent,
    pub quoted_text: String,
    pub headers: ReplyHeaders,
}

/// `Debug` is intentionally not derived: the row holds message content.
#[derive(Clone)]
pub struct OutgoingMessage {
    pub id: i64,
    pub account_id: i64,
    pub source_message_id: Option<i64>,
    pub source_remote_id: String,
    pub source_internet_id: String,
    pub content: DraftContent,
    pub quoted_text: String,
    pub headers: ReplyHeaders,
    pub state: OutgoingState,
    pub revision: i64,
    pub remote_draft_id: Option<String>,
    pub error_code: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
    pub sent_at: Option<i64>,
}

pub(crate) const COLUMNS: &str = "id, account_id, source_message_id, source_remote_id, source_internet_id, \
     mode, to_json, cc_json, subject, body_text, quoted_text, headers_json, state, revision, \
     remote_draft_id, error_code, created_at, updated_at, sent_at";

pub(crate) fn map_row(r: &Row<'_>) -> rusqlite::Result<OutgoingMessage> {
    let mode: String = r.get(5)?;
    let to_json: String = r.get(6)?;
    let cc_json: String = r.get(7)?;
    let headers_json: String = r.get(11)?;
    let state: String = r.get(12)?;
    Ok(OutgoingMessage {
        id: r.get(0)?,
        account_id: r.get(1)?,
        source_message_id: r.get(2)?,
        source_remote_id: r.get(3)?,
        source_internet_id: r.get(4)?,
        content: DraftContent {
            mode: ReplyMode::from_db_str(&mode),
            to: serde_json::from_str(&to_json).unwrap_or_default(),
            cc: serde_json::from_str(&cc_json).unwrap_or_default(),
            subject: r.get(8)?,
            body_text: r.get(9)?,
        },
        quoted_text: r.get(10)?,
        headers: serde_json::from_str(&headers_json).unwrap_or_default(),
        state: OutgoingState::from_db_str(&state),
        revision: r.get(13)?,
        remote_draft_id: r.get(14)?,
        error_code: r.get(15)?,
        created_at: r.get(16)?,
        updated_at: r.get(17)?,
        sent_at: r.get(18)?,
    })
}

fn to_json<T: serde::Serialize>(value: &T) -> String {
    serde_json::to_string(value).expect("plain data always serializes")
}

/// Inserts a draft unless the source message already has an unsent reply.
/// Highest draft id ever issued. An id must not come back after its row is deleted:
/// a late or repeated MCP `send_reply` would then send a different reply.
const LAST_ID_KEY: &str = "outgoing_last_id";

pub(crate) fn insert_draft(
    conn: &Connection,
    new: &NewOutgoing,
    origin: &str,
    client_request_id: Option<&str>,
    now_ms: i64,
) -> rusqlite::Result<bool> {
    let tx = conn.unchecked_transaction()?;
    let inserted = tx.execute(
        r#"INSERT INTO outgoing_messages (
             id, account_id, source_message_id, source_remote_id, source_internet_id, mode,
             to_json, cc_json, subject, body_text, quoted_text, headers_json, state,
             created_at, updated_at, origin, client_request_id)
           VALUES (
             1 + MAX(
               COALESCE((SELECT MAX(id) FROM outgoing_messages), 0),
               COALESCE((SELECT CAST(value AS INTEGER) FROM settings WHERE key = ?15), 0)),
             ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, 'draft', ?12, ?12, ?13, ?14)
           ON CONFLICT(source_message_id)
             WHERE state <> 'sent' AND source_message_id IS NOT NULL
             DO NOTHING"#,
        params![
            new.account_id,
            new.source_message_id,
            new.source_remote_id,
            new.source_internet_id,
            new.content.mode.as_str(),
            to_json(&new.content.to),
            to_json(&new.content.cc),
            new.content.subject,
            new.content.body_text,
            new.quoted_text,
            to_json(&new.headers),
            now_ms,
            origin,
            client_request_id,
            LAST_ID_KEY,
        ],
    )?;
    if inserted == 1 {
        tx.execute(
            "INSERT OR REPLACE INTO settings (key, value) VALUES (?1, ?2)",
            params![LAST_ID_KEY, tx.last_insert_rowid().to_string()],
        )?;
    }
    tx.commit()?;
    Ok(inserted == 1)
}

impl Store {
    /// Returns the unsent reply for the source message, creating it when none exists.
    pub fn open_outgoing_draft(
        &self,
        new: &NewOutgoing,
        now_ms: i64,
    ) -> Result<OutgoingMessage, StoreError> {
        let conn = self.writer_conn();
        insert_draft(&conn, new, "ui", None, now_ms)?;
        let sql = format!(
            "SELECT {COLUMNS} FROM outgoing_messages \
             WHERE source_message_id = ?1 AND state <> 'sent'"
        );
        Ok(conn.query_row(&sql, params![new.source_message_id], map_row)?)
    }

    pub fn get_outgoing(&self, id: i64) -> Result<Option<OutgoingMessage>, StoreError> {
        let sql = format!("SELECT {COLUMNS} FROM outgoing_messages WHERE id = ?1");
        self.reader_conn()
            .query_row(&sql, params![id], map_row)
            .optional()
            .map_err(Into::into)
    }

    /// The newest outgoing reply (any state) for a stored message.
    pub fn latest_outgoing_for_message(
        &self,
        source_message_id: i64,
    ) -> Result<Option<OutgoingMessage>, StoreError> {
        let sql = format!(
            "SELECT {COLUMNS} FROM outgoing_messages WHERE source_message_id = ?1 \
             ORDER BY id DESC LIMIT 1"
        );
        self.reader_conn()
            .query_row(&sql, params![source_message_id], map_row)
            .optional()
            .map_err(Into::into)
    }

    /// Saves edits to a `draft` or `failed` row. Returns the new revision, or `None`
    /// when the row is not editable or `revision` is stale.
    pub fn save_outgoing_draft(
        &self,
        id: i64,
        revision: i64,
        content: &DraftContent,
        now_ms: i64,
    ) -> Result<Option<i64>, StoreError> {
        let n = self.writer_conn().execute(
            r#"UPDATE outgoing_messages
               SET mode = ?3, to_json = ?4, cc_json = ?5, subject = ?6, body_text = ?7,
                   revision = revision + 1, updated_at = ?8
               WHERE id = ?1 AND revision = ?2 AND state IN ('draft','failed')"#,
            params![
                id,
                revision,
                content.mode.as_str(),
                to_json(&content.to),
                to_json(&content.cc),
                content.subject,
                content.body_text,
                now_ms,
            ],
        )?;
        Ok((n == 1).then_some(revision + 1))
    }

    /// Deletes a reply the user discarded. A row being sent cannot be discarded.
    pub fn discard_outgoing(&self, id: i64) -> Result<bool, StoreError> {
        let n = self.writer_conn().execute(
            "DELETE FROM outgoing_messages WHERE id = ?1 AND state IN ('draft','failed','unknown')",
            params![id],
        )?;
        Ok(n == 1)
    }

    /// Claims a `draft` or `failed` row for sending. Only a `true` result may touch the network.
    pub fn begin_send(&self, id: i64, revision: i64, now_ms: i64) -> Result<bool, StoreError> {
        let n = self.writer_conn().execute(
            r#"UPDATE outgoing_messages SET state = 'sending', error_code = NULL, updated_at = ?3
               WHERE id = ?1 AND revision = ?2 AND state IN ('draft','failed')"#,
            params![id, revision, now_ms],
        )?;
        Ok(n == 1)
    }

    /// Claims an `unknown` row because the user explicitly asked to send it again.
    pub fn begin_resend(&self, id: i64, revision: i64, now_ms: i64) -> Result<bool, StoreError> {
        let n = self.writer_conn().execute(
            r#"UPDATE outgoing_messages SET state = 'sending', error_code = NULL, updated_at = ?3
               WHERE id = ?1 AND revision = ?2 AND state = 'unknown'"#,
            params![id, revision, now_ms],
        )?;
        Ok(n == 1)
    }

    pub fn set_outgoing_remote_draft(
        &self,
        id: i64,
        remote_draft_id: Option<&str>,
        now_ms: i64,
    ) -> Result<bool, StoreError> {
        let n = self.writer_conn().execute(
            r#"UPDATE outgoing_messages SET remote_draft_id = ?2, updated_at = ?3
               WHERE id = ?1 AND state = 'sending'"#,
            params![id, remote_draft_id, now_ms],
        )?;
        Ok(n == 1)
    }

    /// Records the result of a send that is in progress.
    pub fn finish_send(
        &self,
        id: i64,
        state: OutgoingState,
        error_code: Option<&str>,
        now_ms: i64,
    ) -> Result<bool, StoreError> {
        let sent_at = (state == OutgoingState::Sent).then_some(now_ms);
        let n = self.writer_conn().execute(
            r#"UPDATE outgoing_messages
               SET state = ?2, error_code = ?3, sent_at = ?4, updated_at = ?5
               WHERE id = ?1 AND state = 'sending'"#,
            params![id, state.as_str(), error_code, sent_at, now_ms],
        )?;
        Ok(n == 1)
    }

    /// The server confirmed that an `unknown` message was sent.
    pub fn confirm_unknown_sent(&self, id: i64, now_ms: i64) -> Result<bool, StoreError> {
        let n = self.writer_conn().execute(
            r#"UPDATE outgoing_messages
               SET state = 'sent', error_code = NULL, sent_at = ?2, updated_at = ?2
               WHERE id = ?1 AND state = 'unknown'"#,
            params![id, now_ms],
        )?;
        Ok(n == 1)
    }

    /// Run once at startup by the instance holding the lock: a send that was still
    /// in progress may or may not have reached the server.
    pub fn recover_interrupted_sends(&self, now_ms: i64) -> Result<usize, StoreError> {
        let n = self.writer_conn().execute(
            r#"UPDATE outgoing_messages
               SET state = 'unknown', error_code = 'interrupted', updated_at = ?1
               WHERE state = 'sending'"#,
            params![now_ms],
        )?;
        Ok(n)
    }
}

#[cfg(test)]
#[path = "outgoing_tests.rs"]
mod tests;
