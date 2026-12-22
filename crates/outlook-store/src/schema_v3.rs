//! Schema V3: outgoing (reply) messages. Additive, so 0.2.1 ignores the table.

use rusqlite::Connection;

const SCHEMA_V3: &str = r#"
CREATE TABLE IF NOT EXISTS outgoing_messages (
  id INTEGER PRIMARY KEY,
  account_id INTEGER NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
  source_message_id INTEGER REFERENCES messages(id) ON DELETE SET NULL,
  source_remote_id TEXT NOT NULL,
  source_internet_id TEXT NOT NULL DEFAULT '',
  mode TEXT NOT NULL,
  to_json TEXT NOT NULL, cc_json TEXT NOT NULL,
  subject TEXT NOT NULL, body_text TEXT NOT NULL,
  quoted_text TEXT NOT NULL DEFAULT '', headers_json TEXT NOT NULL,
  state TEXT NOT NULL CHECK (state IN ('draft','sending','sent','failed','unknown')),
  revision INTEGER NOT NULL DEFAULT 1,
  origin TEXT NOT NULL DEFAULT 'ui', client_request_id TEXT,
  remote_draft_id TEXT, error_code TEXT,
  created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL, sent_at INTEGER
);
CREATE UNIQUE INDEX IF NOT EXISTS idx_outgoing_active
  ON outgoing_messages(source_message_id)
  WHERE state <> 'sent' AND source_message_id IS NOT NULL;
CREATE UNIQUE INDEX IF NOT EXISTS idx_outgoing_request
  ON outgoing_messages(client_request_id) WHERE client_request_id IS NOT NULL;
"#;

/// Creates the V3 tables and records the version in one transaction.
pub(crate) fn migrate_v3(conn: &Connection) -> rusqlite::Result<()> {
    let tx = conn.unchecked_transaction()?;
    tx.execute_batch(SCHEMA_V3)?;
    tx.execute(
        "INSERT OR REPLACE INTO schema_meta (key, value) VALUES ('schema_version', '3')",
        [],
    )?;
    tx.commit()
}

#[cfg(test)]
mod tests {
    use crate::schema::{configure_connection, run_migrations};
    use rusqlite::Connection;

    fn version(conn: &Connection) -> String {
        conn.query_row(
            "SELECT value FROM schema_meta WHERE key = 'schema_version'",
            [],
            |r| r.get(0),
        )
        .unwrap()
    }

    #[test]
    fn upgrades_a_populated_v2_database_and_can_run_again() {
        let conn = Connection::open_in_memory().unwrap();
        configure_connection(&conn, false).unwrap();
        run_migrations(&conn).unwrap();
        conn.execute_batch(
            "DROP TABLE outgoing_messages;
             UPDATE schema_meta SET value = '2' WHERE key = 'schema_version';
             INSERT INTO settings (key, value) VALUES ('keep', 'me');",
        )
        .unwrap();

        run_migrations(&conn).unwrap();
        run_migrations(&conn).unwrap();

        assert_eq!(version(&conn), "4");
        let kept: String = conn
            .query_row("SELECT value FROM settings WHERE key = 'keep'", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(kept, "me");
        conn.query_row("SELECT COUNT(*) FROM outgoing_messages", [], |r| {
            r.get::<_, i64>(0)
        })
        .unwrap();
    }

    #[test]
    fn never_lowers_a_newer_version() {
        let conn = Connection::open_in_memory().unwrap();
        configure_connection(&conn, false).unwrap();
        run_migrations(&conn).unwrap();
        conn.execute(
            "UPDATE schema_meta SET value = '9' WHERE key = 'schema_version'",
            [],
        )
        .unwrap();
        run_migrations(&conn).unwrap();
        assert_eq!(version(&conn), "9");
    }
}
