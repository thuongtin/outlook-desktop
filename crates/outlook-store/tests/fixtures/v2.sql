-- v0.2.0 SCHEMA_V2 plus new V1 index
CREATE INDEX IF NOT EXISTS idx_messages_internet_identity
  ON messages (account_id, TRIM(internet_message_id), id)
  WHERE TRIM(internet_message_id) <> '';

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
UPDATE schema_meta SET value = '2' WHERE key = 'schema_version';
