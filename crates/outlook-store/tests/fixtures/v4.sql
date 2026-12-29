-- v0.3.0 SCHEMA_V4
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
UPDATE schema_meta SET value = '4' WHERE key = 'schema_version';
