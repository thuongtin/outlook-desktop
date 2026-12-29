use crate::schema_v3::migrate_v3;
use crate::schema_v4::migrate_v4;
use std::path::Path;

use rusqlite::Connection;

const SCHEMA_V1: &str = r#"
CREATE TABLE IF NOT EXISTS schema_meta (
  key   TEXT PRIMARY KEY,
  value TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS accounts (
  id                  INTEGER PRIMARY KEY AUTOINCREMENT,
  email               TEXT NOT NULL UNIQUE COLLATE NOCASE,
  client_id           TEXT NOT NULL DEFAULT '9e5f94bc-e8a4-4e73-b8be-63364c29d753',
  protocol            TEXT NOT NULL DEFAULT 'auto',
  auth_state          TEXT NOT NULL DEFAULT 'not_logged_in',
  refresh_token_enc   TEXT,
  access_token_enc    TEXT,
  access_expires_at   INTEGER,
  password_enc        TEXT,
  granted_scope       TEXT NOT NULL DEFAULT '',
  last_error_code     TEXT,
  last_error_message  TEXT,
  last_error_at       INTEGER,
  consecutive_errors  INTEGER NOT NULL DEFAULT 0,
  next_retry_at       INTEGER,
  last_checked_at     INTEGER,
  last_success_at     INTEGER,
  last_refresh_at     INTEGER,
  unread_count        INTEGER NOT NULL DEFAULT 0,
  total_count         INTEGER NOT NULL DEFAULT 0,
  enabled             INTEGER NOT NULL DEFAULT 1,
  created_at          INTEGER NOT NULL,
  updated_at          INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS folders (
  id                  INTEGER PRIMARY KEY AUTOINCREMENT,
  account_id          INTEGER NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
  remote_id           TEXT NOT NULL,
  display_name        TEXT NOT NULL,
  well_known_role     TEXT,
  unread_count        INTEGER NOT NULL DEFAULT 0,
  total_count         INTEGER NOT NULL DEFAULT 0,
  imap_uidvalidity    INTEGER,
  imap_last_uid       INTEGER,
  delta_link          TEXT,
  updated_at          INTEGER NOT NULL,
  UNIQUE (account_id, remote_id)
);

CREATE TABLE IF NOT EXISTS messages (
  id                        INTEGER PRIMARY KEY AUTOINCREMENT,
  account_id                INTEGER NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
  folder_id                 INTEGER NOT NULL REFERENCES folders(id) ON DELETE CASCADE,
  remote_id                 TEXT NOT NULL,
  internet_message_id       TEXT NOT NULL DEFAULT '',
  received_at               INTEGER NOT NULL,
  first_seen_at             INTEGER NOT NULL,
  subject                   TEXT NOT NULL DEFAULT '',
  sender_name               TEXT NOT NULL DEFAULT '',
  sender_email              TEXT NOT NULL DEFAULT '',
  to_recipients_json        TEXT NOT NULL DEFAULT '[]',
  cc_recipients_json        TEXT NOT NULL DEFAULT '[]',
  snippet                   TEXT NOT NULL DEFAULT '',
  body_text                 TEXT,
  body_html_sanitized       TEXT,
  raw_headers               TEXT,
  has_blocked_remote_images INTEGER NOT NULL DEFAULT 0,
  raw_mime_sha256           TEXT,
  size_bytes                INTEGER NOT NULL DEFAULT 0,
  otp_code                  TEXT,
  priority                  TEXT NOT NULL DEFAULT 'normal',
  is_read                   INTEGER NOT NULL DEFAULT 0,
  has_attachments           INTEGER NOT NULL DEFAULT 0,
  attachments_json          TEXT NOT NULL DEFAULT '[]',
  folded_search_text        TEXT NOT NULL DEFAULT '',
  UNIQUE (account_id, remote_id)
);

CREATE INDEX IF NOT EXISTS idx_messages_account_received
  ON messages (account_id, received_at DESC, id DESC);
CREATE INDEX IF NOT EXISTS idx_messages_folder_received
  ON messages (folder_id, received_at DESC, id DESC);
CREATE INDEX IF NOT EXISTS idx_messages_received
  ON messages (received_at DESC, id DESC);
CREATE INDEX IF NOT EXISTS idx_messages_internet_identity
  ON messages (account_id, TRIM(internet_message_id), id)
  WHERE TRIM(internet_message_id) <> '';
CREATE INDEX IF NOT EXISTS idx_messages_otp
  ON messages (otp_code) WHERE otp_code IS NOT NULL;

CREATE VIRTUAL TABLE IF NOT EXISTS messages_fts USING fts5(
  subject,
  sender_name,
  sender_email,
  snippet,
  body_text,
  folded_search_text,
  otp_code,
  content='messages',
  content_rowid='id',
  tokenize='unicode61 remove_diacritics 2'
);

CREATE TRIGGER IF NOT EXISTS messages_ai AFTER INSERT ON messages BEGIN
  INSERT INTO messages_fts(
    rowid, subject, sender_name, sender_email, snippet, body_text, folded_search_text, otp_code
  ) VALUES (
    new.id, new.subject, new.sender_name, new.sender_email, new.snippet,
    COALESCE(new.body_text, ''), new.folded_search_text, COALESCE(new.otp_code, '')
  );
END;

CREATE TRIGGER IF NOT EXISTS messages_ad AFTER DELETE ON messages BEGIN
  INSERT INTO messages_fts(
    messages_fts, rowid, subject, sender_name, sender_email, snippet, body_text, folded_search_text, otp_code
  ) VALUES (
    'delete', old.id, old.subject, old.sender_name, old.sender_email, old.snippet,
    COALESCE(old.body_text, ''), old.folded_search_text, COALESCE(old.otp_code, '')
  );
END;

CREATE TRIGGER IF NOT EXISTS messages_au AFTER UPDATE ON messages BEGIN
  INSERT INTO messages_fts(
    messages_fts, rowid, subject, sender_name, sender_email, snippet, body_text, folded_search_text, otp_code
  ) VALUES (
    'delete', old.id, old.subject, old.sender_name, old.sender_email, old.snippet,
    COALESCE(old.body_text, ''), old.folded_search_text, COALESCE(old.otp_code, '')
  );
  INSERT INTO messages_fts(
    rowid, subject, sender_name, sender_email, snippet, body_text, folded_search_text, otp_code
  ) VALUES (
    new.id, new.subject, new.sender_name, new.sender_email, new.snippet,
    COALESCE(new.body_text, ''), new.folded_search_text, COALESCE(new.otp_code, '')
  );
END;

CREATE TABLE IF NOT EXISTS settings (
  key   TEXT PRIMARY KEY,
  value TEXT NOT NULL
);

INSERT OR IGNORE INTO schema_meta (key, value) VALUES ('schema_version', '1');
"#;

const SCHEMA_V2: &str = r#"
CREATE TABLE IF NOT EXISTS contact_index (
  email         TEXT NOT NULL COLLATE NOCASE,
  display_name  TEXT NOT NULL DEFAULT '',
  role          TEXT NOT NULL,
  message_count INTEGER NOT NULL DEFAULT 1,
  last_seen_at  INTEGER NOT NULL DEFAULT 0,
  PRIMARY KEY (email, role)
);

CREATE INDEX IF NOT EXISTS idx_contact_index_role_email
  ON contact_index (role, email COLLATE NOCASE);
CREATE INDEX IF NOT EXISTS idx_contact_index_role_name
  ON contact_index (role, display_name COLLATE NOCASE);
CREATE INDEX IF NOT EXISTS idx_contact_index_role_rank
  ON contact_index (role, message_count DESC, last_seen_at DESC);

CREATE TABLE IF NOT EXISTS message_recipients (
  message_id INTEGER NOT NULL REFERENCES messages(id) ON DELETE CASCADE,
  email      TEXT NOT NULL COLLATE NOCASE,
  name       TEXT NOT NULL DEFAULT '',
  PRIMARY KEY (message_id, email)
);

CREATE INDEX IF NOT EXISTS idx_message_recipients_email
  ON message_recipients (email COLLATE NOCASE, message_id);
CREATE INDEX IF NOT EXISTS idx_message_recipients_name
  ON message_recipients (name COLLATE NOCASE, message_id);

CREATE TABLE IF NOT EXISTS recent_searches (
  query      TEXT PRIMARY KEY,
  used_count INTEGER NOT NULL DEFAULT 1,
  last_used  INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_recent_searches_last_used
  ON recent_searches (last_used DESC);

CREATE TABLE IF NOT EXISTS palette_recents (
  item_key   TEXT PRIMARY KEY,
  used_count INTEGER NOT NULL DEFAULT 1,
  last_used  INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_palette_recents_last_used
  ON palette_recents (last_used DESC);

CREATE INDEX IF NOT EXISTS idx_messages_sender_email
  ON messages (sender_email COLLATE NOCASE, received_at DESC);
CREATE INDEX IF NOT EXISTS idx_messages_unread_received
  ON messages (is_read, received_at DESC) WHERE is_read = 0;
CREATE INDEX IF NOT EXISTS idx_messages_attachments_received
  ON messages (has_attachments, received_at DESC) WHERE has_attachments = 1;
"#;

pub fn configure_connection(conn: &Connection, is_file_backed: bool) -> rusqlite::Result<()> {
    conn.pragma_update(None, "foreign_keys", "ON")?;
    conn.pragma_update(None, "busy_timeout", 5_000)?;
    if is_file_backed {
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;
    }
    Ok(())
}

pub fn run_migrations(conn: &Connection) -> rusqlite::Result<()> {
    // Even the V1 index, V2 contact backfill and version markers must roll
    // back together if a later step fails (e.g. disk full during V4).
    let tx = conn.unchecked_transaction()?;
    tx.execute_batch(SCHEMA_V1)?;
    let version: String = tx.query_row(
        "SELECT value FROM schema_meta WHERE key = 'schema_version'",
        [],
        |r| r.get(0),
    )?;
    let version = version.parse::<u32>().map_err(|err| {
        rusqlite::Error::FromSqlConversionFailure(0, rusqlite::types::Type::Text, Box::new(err))
    })?;

    tx.execute_batch(SCHEMA_V2)?;
    if version < 2 {
        backfill_v2_contacts(&tx)?;
        tx.execute(
            "INSERT OR REPLACE INTO schema_meta (key, value) VALUES ('schema_version', '2')",
            [],
        )?;
    }
    if version < 3 {
        migrate_v3(&tx)?;
    }
    if version < 4 {
        migrate_v4(&tx)?;
    }
    tx.commit()
}

fn backfill_v2_contacts(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute(
        r#"INSERT INTO contact_index (email, display_name, role, message_count, last_seen_at)
           SELECT LOWER(TRIM(sender_email)) AS email,
                  MAX(sender_name) AS display_name,
                  'sender' AS role,
                  COUNT(*) AS message_count,
                  MAX(received_at) AS last_seen_at
           FROM messages
           WHERE TRIM(sender_email) != ''
           GROUP BY LOWER(TRIM(sender_email))
           ON CONFLICT(email, role) DO UPDATE SET
             display_name = CASE WHEN excluded.display_name != '' THEN excluded.display_name ELSE contact_index.display_name END,
             message_count = MAX(contact_index.message_count, excluded.message_count),
             last_seen_at = MAX(contact_index.last_seen_at, excluded.last_seen_at)"#,
        [],
    )?;

    let mut stmt = conn.prepare(
        "SELECT id, received_at, to_recipients_json, cc_recipients_json FROM messages WHERE to_recipients_json != '[]' OR cc_recipients_json != '[]'",
    )?;
    let rows = stmt.query_map([], |r| {
        Ok((
            r.get::<_, i64>(0)?,
            r.get::<_, i64>(1)?,
            r.get::<_, String>(2)?,
            r.get::<_, String>(3)?,
        ))
    })?;
    let mut to_backfill = Vec::new();
    for row in rows {
        to_backfill.push(row?);
    }
    drop(stmt);

    for (msg_id, received_at, to_json, cc_json) in to_backfill {
        let mut addrs: Vec<outlook_core::EmailAddress> =
            serde_json::from_str(&to_json).unwrap_or_default();
        let cc: Vec<outlook_core::EmailAddress> =
            serde_json::from_str(&cc_json).unwrap_or_default();
        addrs.extend(cc);
        index_message_recipients_conn(conn, msg_id, &addrs, received_at)?;
    }
    Ok(())
}

pub(crate) fn upsert_contact_conn(
    conn: &Connection,
    email: &str,
    display_name: &str,
    role: &str,
    seen_at: i64,
    delta_count: i64,
) -> rusqlite::Result<()> {
    let normalized = email.trim().to_ascii_lowercase();
    if normalized.is_empty() {
        return Ok(());
    }
    let clean_name = display_name.trim();
    conn.execute(
        r#"INSERT INTO contact_index (email, display_name, role, message_count, last_seen_at)
           VALUES (?1, ?2, ?3, MAX(1, ?4), ?5)
           ON CONFLICT(email, role) DO UPDATE SET
             display_name = CASE
               WHEN excluded.display_name != '' THEN excluded.display_name
               ELSE contact_index.display_name
             END,
             message_count = contact_index.message_count + ?4,
             last_seen_at = MAX(contact_index.last_seen_at, excluded.last_seen_at)"#,
        rusqlite::params![normalized, clean_name, role, delta_count, seen_at],
    )?;
    Ok(())
}

pub(crate) fn rebuild_contact_index_conn(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute("DELETE FROM contact_index", [])?;
    conn.execute(
        r#"INSERT INTO contact_index (email, display_name, role, message_count, last_seen_at)
           SELECT LOWER(TRIM(sender_email)) AS email,
                  MAX(TRIM(sender_name)) AS display_name,
                  'sender' AS role,
                  COUNT(*) AS message_count,
                  MAX(received_at) AS last_seen_at
           FROM messages
           WHERE TRIM(sender_email) != ''
           GROUP BY LOWER(TRIM(sender_email))"#,
        [],
    )?;
    conn.execute(
        r#"INSERT INTO contact_index (email, display_name, role, message_count, last_seen_at)
           SELECT LOWER(TRIM(mr.email)) AS email,
                  MAX(TRIM(mr.name)) AS display_name,
                  'recipient' AS role,
                  COUNT(*) AS message_count,
                  MAX(m.received_at) AS last_seen_at
           FROM message_recipients mr
           JOIN messages m ON m.id = mr.message_id
           WHERE TRIM(mr.email) != ''
           GROUP BY LOWER(TRIM(mr.email))"#,
        [],
    )?;
    Ok(())
}

pub(crate) fn index_message_recipients_conn(
    conn: &Connection,
    message_id: i64,
    recipients: &[outlook_core::EmailAddress],
    seen_at: i64,
) -> rusqlite::Result<()> {
    for addr in recipients {
        let normalized = addr.address.trim().to_ascii_lowercase();
        if normalized.is_empty() {
            continue;
        }
        let clean_name = addr.name.trim();
        let inserted = conn.execute(
            r#"INSERT OR IGNORE INTO message_recipients (message_id, email, name)
               VALUES (?1, ?2, ?3)"#,
            rusqlite::params![message_id, normalized, clean_name],
        )?;
        if inserted == 0 && !clean_name.is_empty() {
            conn.execute(
                r#"UPDATE message_recipients
                   SET name = ?3
                   WHERE message_id = ?1 AND email = ?2 AND name = ''"#,
                rusqlite::params![message_id, normalized, clean_name],
            )?;
        }
        upsert_contact_conn(
            conn,
            &normalized,
            clean_name,
            "recipient",
            seen_at,
            i64::from(inserted > 0),
        )?;
    }
    Ok(())
}

#[cfg(unix)]
pub fn prepare_db_permissions(db_path: &Path, harden_parent: bool) -> std::io::Result<()> {
    use std::fs::OpenOptions;
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};

    if harden_parent
        && let Some(parent) = db_path.parent()
        && parent.exists()
    {
        std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o700))?;
    }
    if !db_path.exists() {
        let _ = OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .mode(0o600)
            .open(db_path)?;
    }
    harden_db_permissions(db_path, harden_parent)
}

#[cfg(not(unix))]
pub fn prepare_db_permissions(_db_path: &Path, _harden_parent: bool) -> std::io::Result<()> {
    Ok(())
}

#[cfg(unix)]
pub fn harden_db_permissions(db_path: &Path, harden_parent: bool) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;

    if harden_parent
        && let Some(parent) = db_path.parent()
        && parent.exists()
    {
        std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o700))?;
    }
    let mut paths = vec![db_path.to_path_buf()];
    if let Some(base) = db_path.to_str() {
        paths.push(std::path::PathBuf::from(format!("{base}-wal")));
        paths.push(std::path::PathBuf::from(format!("{base}-shm")));
    }
    for p in paths {
        if p.exists() {
            std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o600))?;
        }
    }
    Ok(())
}

#[cfg(not(unix))]
pub fn harden_db_permissions(_db_path: &Path, _harden_parent: bool) -> std::io::Result<()> {
    Ok(())
}
