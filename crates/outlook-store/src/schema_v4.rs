//! Schema V4: notification rules, their work queue and the outbox. Additive, so 0.2.1
//! ignores the tables (its inserts still fire the triggers; stale rows are dropped later).

use rusqlite::Connection;

const SCHEMA_V4: &str = r#"
CREATE TABLE IF NOT EXISTS notify_rules (
  id INTEGER PRIMARY KEY AUTOINCREMENT, name TEXT NOT NULL, definition_json TEXT NOT NULL,
  enabled INTEGER NOT NULL DEFAULT 0, enabled_at INTEGER,
  template_key TEXT, created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS rule_eval_queue (
  message_id INTEGER PRIMARY KEY REFERENCES messages(id) ON DELETE CASCADE,
  attempts INTEGER NOT NULL DEFAULT 0, next_attempt_at INTEGER NOT NULL DEFAULT 0,
  state TEXT NOT NULL DEFAULT 'pending', error_code TEXT
);
CREATE TABLE IF NOT EXISTS notify_outbox (
  id INTEGER PRIMARY KEY, account_key TEXT NOT NULL, message_key TEXT NOT NULL,
  message_id INTEGER, rule_names_json TEXT NOT NULL,
  rule_ids_json TEXT NOT NULL DEFAULT '[]', payload_text TEXT NOT NULL,
  state TEXT NOT NULL CHECK (state IN ('pending','sending','sent','failed','unknown')),
  attempts INTEGER NOT NULL DEFAULT 0, next_attempt_at INTEGER NOT NULL DEFAULT 0,
  telegram_message_id INTEGER, error_code TEXT,
  created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL,
  UNIQUE(account_key, message_key)
);
CREATE INDEX IF NOT EXISTS idx_notify_outbox_due ON notify_outbox(state, next_attempt_at);
CREATE TRIGGER IF NOT EXISTS messages_rule_enqueue AFTER INSERT ON messages
WHEN EXISTS (SELECT 1 FROM notify_rules WHERE enabled = 1)
BEGIN
  INSERT OR IGNORE INTO rule_eval_queue(message_id) VALUES (NEW.id);
END;
-- A server search can store a new mail outside the Inbox before the Inbox sync sees it;
-- that sync then only moves the row, so the insert trigger alone would miss it.
CREATE TRIGGER IF NOT EXISTS messages_rule_enqueue_inbox AFTER UPDATE OF folder_id ON messages
WHEN OLD.folder_id <> NEW.folder_id
  AND EXISTS (SELECT 1 FROM folders WHERE id = NEW.folder_id AND well_known_role = 'inbox')
  AND EXISTS (SELECT 1 FROM notify_rules WHERE enabled = 1)
BEGIN
  INSERT OR IGNORE INTO rule_eval_queue(message_id) VALUES (NEW.id);
END;
-- A server search can also create the Inbox folder before its role is known. Mail stored
-- there was skipped then, so it is queued again when the folder turns out to be the Inbox.
CREATE TRIGGER IF NOT EXISTS folders_rule_enqueue_inbox AFTER UPDATE OF well_known_role ON folders
WHEN NEW.well_known_role = 'inbox' AND OLD.well_known_role IS NOT 'inbox'
  AND EXISTS (SELECT 1 FROM notify_rules WHERE enabled = 1)
BEGIN
  INSERT OR IGNORE INTO rule_eval_queue(message_id)
  SELECT id FROM messages WHERE folder_id = NEW.id;
END;
"#;

/// Creates the V4 tables and records the version in one transaction.
pub(crate) fn migrate_v4(conn: &Connection) -> rusqlite::Result<()> {
    let tx = conn.unchecked_transaction()?;
    tx.execute_batch(SCHEMA_V4)?;
    tx.execute(
        "INSERT OR REPLACE INTO schema_meta (key, value) VALUES ('schema_version', '4')",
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
    fn upgrades_a_v3_database_and_old_migrations_still_accept_inserts() {
        let conn = Connection::open_in_memory().unwrap();
        configure_connection(&conn, false).unwrap();
        run_migrations(&conn).unwrap();
        conn.execute_batch(
            "DROP TRIGGER messages_rule_enqueue;
             DROP TRIGGER messages_rule_enqueue_inbox;
             DROP TRIGGER folders_rule_enqueue_inbox;
             DROP TABLE rule_eval_queue;
             DROP TABLE notify_outbox;
             DROP TABLE notify_rules;
             UPDATE schema_meta SET value = '3' WHERE key = 'schema_version';",
        )
        .unwrap();
        run_migrations(&conn).unwrap();
        run_migrations(&conn).unwrap();
        assert_eq!(version(&conn), "4");

        // 0.2.1 only runs the V1 and V2 statements: they must leave a V4 database usable,
        // and its inserts must keep working with the triggers in place.
        conn.execute_batch(
            "INSERT INTO notify_rules (name, definition_json, enabled, enabled_at, created_at, updated_at)
               VALUES ('r', '{}', 1, 0, 0, 0);
             INSERT INTO accounts (email, client_id, created_at, updated_at)
               VALUES ('a@example.com', 'c', 0, 0);
             INSERT INTO folders (account_id, remote_id, display_name, updated_at)
               VALUES (1, 'inbox', 'Inbox', 0);
             INSERT INTO messages (account_id, folder_id, remote_id, received_at, first_seen_at)
               VALUES (1, 1, 'm1', 1, 1);",
        )
        .unwrap();
        let queued: i64 = conn
            .query_row("SELECT COUNT(*) FROM rule_eval_queue", [], |r| r.get(0))
            .unwrap();
        assert_eq!(queued, 1);
    }
}
