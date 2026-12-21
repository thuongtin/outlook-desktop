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

INSERT OR REPLACE INTO schema_meta (key, value) VALUES ('schema_version', '1');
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
    conn.execute_batch(SCHEMA_V1)?;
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
