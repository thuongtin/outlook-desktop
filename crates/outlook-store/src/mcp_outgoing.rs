//! Replies created through MCP, and the hourly budget for sending them.

use rusqlite::{Connection, OptionalExtension, params};

use crate::outgoing::{COLUMNS, NewOutgoing, OutgoingMessage, insert_draft, map_row};
use crate::store::{Store, StoreError};

const ORIGIN: &str = "mcp";
const SEND_LOG_KEY: &str = "mcp_send_log";
const WINDOW_MS: i64 = 60 * 60 * 1000;

pub enum McpDraft {
    Created(OutgoingMessage),
    /// The request id was used before; nothing was written.
    Replayed(OutgoingMessage),
    /// The message already has an unsent reply that this request did not create.
    Exists,
}

fn by_request(conn: &Connection, request_id: &str) -> rusqlite::Result<Option<OutgoingMessage>> {
    let sql = format!("SELECT {COLUMNS} FROM outgoing_messages WHERE client_request_id = ?1");
    conn.query_row(&sql, params![request_id], map_row)
        .optional()
}

impl Store {
    pub fn mcp_draft_by_request(
        &self,
        request_id: &str,
    ) -> Result<Option<OutgoingMessage>, StoreError> {
        Ok(by_request(&self.reader_conn(), request_id)?)
    }

    pub fn create_mcp_draft(
        &self,
        new: &NewOutgoing,
        request_id: &str,
        now_ms: i64,
    ) -> Result<McpDraft, StoreError> {
        let conn = self.writer_conn();
        if let Some(row) = by_request(&conn, request_id)? {
            return Ok(McpDraft::Replayed(row));
        }
        if !insert_draft(&conn, new, ORIGIN, Some(request_id), now_ms)? {
            return Ok(McpDraft::Exists);
        }
        let row = by_request(&conn, request_id)?.ok_or(rusqlite::Error::QueryReturnedNoRows)?;
        Ok(McpDraft::Created(row))
    }

    pub fn is_mcp_draft(&self, id: i64) -> Result<bool, StoreError> {
        Ok(self.reader_conn().query_row(
            "SELECT EXISTS(SELECT 1 FROM outgoing_messages WHERE id = ?1 AND origin = ?2)",
            params![id, ORIGIN],
            |r| r.get(0),
        )?)
    }

    /// Takes one of `limit` send slots of the last hour. `false` when all are used.
    /// The log is stored, so restarting the app does not reset it.
    pub fn reserve_mcp_send(&self, limit: usize, now_ms: i64) -> Result<bool, StoreError> {
        // Held across the read and the write so two requests cannot take the same slot.
        let conn = self.writer_conn();
        let stored: Option<String> = conn
            .query_row(
                "SELECT value FROM settings WHERE key = ?1",
                params![SEND_LOG_KEY],
                |r| r.get(0),
            )
            .optional()?;
        let mut log: Vec<i64> = match stored {
            // An unreadable log must not open the budget again.
            Some(json) => match serde_json::from_str(&json) {
                Ok(log) => log,
                Err(_) => vec![now_ms; limit],
            },
            None => Vec::new(),
        };
        // A clock set back must not free slots either, so later times are kept.
        log.retain(|at| now_ms - at < WINDOW_MS);
        let free = log.len() < limit;
        if free {
            log.push(now_ms);
        }
        conn.execute(
            "INSERT OR REPLACE INTO settings (key, value) VALUES (?1, ?2)",
            params![
                SEND_LOG_KEY,
                serde_json::to_string(&log).unwrap_or_default()
            ],
        )?;
        Ok(free)
    }
}
