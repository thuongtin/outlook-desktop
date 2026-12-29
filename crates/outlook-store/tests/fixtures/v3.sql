-- v0.3.0 SCHEMA_V3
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
UPDATE schema_meta SET value = '3' WHERE key = 'schema_version';
