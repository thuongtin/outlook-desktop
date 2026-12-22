//! Notification rules, their evaluation queue and the outbox (schema V4).

use outlook_core::EmailAddress;
use rusqlite::{OptionalExtension, params};

use crate::store::{Store, StoreError};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotifyRule {
    pub id: i64,
    pub name: String,
    pub definition_json: String,
    pub enabled: bool,
    /// Mail received before this is never reported by the rule.
    pub enabled_at: Option<i64>,
    pub template_key: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
}

/// A message waiting to be checked against the rules.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct QueuedCheck {
    pub message_id: i64,
    pub attempts: u32,
}

/// Where a message is, as far as the rules care.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RuleFolder {
    Inbox,
    Junk,
    /// Rules never report mail from any other folder.
    Other,
}

/// The V4 triggers only queue mail that turns out to be in the Inbox. These do the same for
/// Junk. They are temporary, so they live on the writing connection and leave the schema alone.
const JUNK_TRIGGERS: &str = r#"
CREATE TEMP TRIGGER IF NOT EXISTS messages_rule_enqueue_junk AFTER UPDATE OF folder_id ON main.messages
WHEN OLD.folder_id <> NEW.folder_id
  AND EXISTS (SELECT 1 FROM folders WHERE id = NEW.folder_id AND well_known_role = 'junk')
  AND EXISTS (SELECT 1 FROM notify_rules WHERE enabled = 1)
BEGIN
  INSERT OR IGNORE INTO rule_eval_queue(message_id) VALUES (NEW.id);
END;
CREATE TEMP TRIGGER IF NOT EXISTS folders_rule_enqueue_junk AFTER UPDATE OF well_known_role ON main.folders
WHEN NEW.well_known_role = 'junk' AND OLD.well_known_role IS NOT 'junk'
  AND EXISTS (SELECT 1 FROM notify_rules WHERE enabled = 1)
BEGIN
  INSERT OR IGNORE INTO rule_eval_queue(message_id)
  SELECT id FROM messages WHERE folder_id = NEW.id;
END;
"#;

pub(crate) fn install_junk_rule_triggers(conn: &rusqlite::Connection) -> rusqlite::Result<()> {
    conn.execute_batch(JUNK_TRIGGERS)
}

/// Everything a rule can look at.
#[derive(Clone)]
pub struct RuleCandidate {
    pub account_email: String,
    pub account_created_at: i64,
    pub folder: RuleFolder,
    pub internet_message_id: String,
    pub received_at: i64,
    pub subject: String,
    pub sender_name: String,
    pub sender_email: String,
    pub recipients: Vec<String>,
    pub snippet: String,
    /// `None` until the full message has been downloaded.
    pub body_text: Option<String>,
}

/// A rule that matched, as it was when it was evaluated.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuleRef {
    pub id: i64,
    pub enabled_at: i64,
    pub definition_json: String,
}

/// One notification. The payload is not `Debug`-printed: it quotes the mail.
#[derive(Clone, PartialEq, Eq)]
pub struct NotifyEntry {
    pub id: i64,
    pub account_key: String,
    pub message_key: String,
    pub message_id: Option<i64>,
    pub rule_names: Vec<String>,
    pub payload_text: String,
    pub state: String,
    pub attempts: u32,
    pub error_code: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
}

fn map_rule(r: &rusqlite::Row<'_>) -> rusqlite::Result<NotifyRule> {
    Ok(NotifyRule {
        id: r.get(0)?,
        name: r.get(1)?,
        definition_json: r.get(2)?,
        enabled: r.get::<_, i64>(3)? != 0,
        enabled_at: r.get(4)?,
        template_key: r.get(5)?,
        created_at: r.get(6)?,
        updated_at: r.get(7)?,
    })
}

fn addresses(json: &str) -> Vec<String> {
    serde_json::from_str::<Vec<EmailAddress>>(json)
        .unwrap_or_default()
        .into_iter()
        .map(|a| a.address)
        .collect()
}

impl Store {
    /// Stores a new rule, switched off.
    pub fn create_rule(
        &self,
        name: &str,
        definition_json: &str,
        template_key: Option<&str>,
        now_ms: i64,
    ) -> Result<i64, StoreError> {
        let conn = self.writer_conn();
        conn.execute(
            r#"INSERT INTO notify_rules (name, definition_json, template_key, created_at, updated_at)
               VALUES (?1, ?2, ?3, ?4, ?4)"#,
            params![name, definition_json, template_key, now_ms],
        )?;
        Ok(conn.last_insert_rowid())
    }

    /// Changing the conditions of an enabled rule moves its starting mark to now.
    pub fn update_rule(
        &self,
        id: i64,
        name: &str,
        definition_json: &str,
        now_ms: i64,
    ) -> Result<bool, StoreError> {
        let changed = self.writer_conn().execute(
            r#"UPDATE notify_rules
               SET name = ?2,
                   enabled_at = CASE WHEN enabled = 1 AND definition_json <> ?3
                                     THEN ?4 ELSE enabled_at END,
                   definition_json = ?3,
                   updated_at = ?4
               WHERE id = ?1"#,
            params![id, name, definition_json, now_ms],
        )?;
        Ok(changed > 0)
    }

    /// Switching a rule on sets its starting mark, so older mail is not reported.
    pub fn set_rule_enabled(
        &self,
        id: i64,
        enabled: bool,
        now_ms: i64,
    ) -> Result<bool, StoreError> {
        let changed = self.writer_conn().execute(
            r#"UPDATE notify_rules
               SET enabled_at = CASE WHEN ?2 = 1 AND enabled = 0 THEN ?3 ELSE enabled_at END,
                   enabled = ?2,
                   updated_at = ?3
               WHERE id = ?1"#,
            params![id, i64::from(enabled), now_ms],
        )?;
        Ok(changed > 0)
    }

    pub fn delete_rule(&self, id: i64) -> Result<bool, StoreError> {
        let n = self
            .writer_conn()
            .execute("DELETE FROM notify_rules WHERE id = ?1", params![id])?;
        Ok(n > 0)
    }

    pub fn list_rules(&self) -> Result<Vec<NotifyRule>, StoreError> {
        let conn = self.reader_conn();
        let mut stmt = conn.prepare(
            r#"SELECT id, name, definition_json, enabled, enabled_at, template_key,
                      created_at, updated_at
               FROM notify_rules ORDER BY id"#,
        )?;
        let rows = stmt.query_map([], map_rule)?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    pub fn due_rule_checks(
        &self,
        now_ms: i64,
        limit: usize,
    ) -> Result<Vec<QueuedCheck>, StoreError> {
        let conn = self.reader_conn();
        let mut stmt = conn.prepare(
            r#"SELECT message_id, attempts FROM rule_eval_queue
               WHERE state = 'pending' AND next_attempt_at <= ?1
               ORDER BY next_attempt_at, message_id LIMIT ?2"#,
        )?;
        let rows = stmt.query_map(params![now_ms, limit as i64], |r| {
            Ok(QueuedCheck {
                message_id: r.get(0)?,
                attempts: r.get(1)?,
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    pub fn rule_candidate(&self, message_id: i64) -> Result<Option<RuleCandidate>, StoreError> {
        let conn = self.reader_conn();
        let found = conn
            .query_row(
                r#"SELECT a.email, a.created_at, f.well_known_role, m.internet_message_id,
                          m.received_at, m.subject, m.sender_name, m.sender_email,
                          m.to_recipients_json, m.cc_recipients_json, m.snippet,
                          CASE WHEN m.body_text IS NOT NULL THEN m.body_text
                               WHEN m.body_html_sanitized IS NOT NULL THEN '' END
                   FROM messages m
                   JOIN accounts a ON a.id = m.account_id
                   JOIN folders f ON f.id = m.folder_id
                   WHERE m.id = ?1"#,
                params![message_id],
                |r| {
                    let mut recipients = addresses(&r.get::<_, String>(8)?);
                    recipients.extend(addresses(&r.get::<_, String>(9)?));
                    Ok(RuleCandidate {
                        account_email: r.get(0)?,
                        account_created_at: r.get(1)?,
                        folder: match r.get::<_, Option<String>>(2)?.as_deref() {
                            Some("inbox") => RuleFolder::Inbox,
                            Some("junk") => RuleFolder::Junk,
                            _ => RuleFolder::Other,
                        },
                        internet_message_id: r.get(3)?,
                        received_at: r.get(4)?,
                        subject: r.get(5)?,
                        sender_name: r.get(6)?,
                        sender_email: r.get(7)?,
                        recipients,
                        snippet: r.get(10)?,
                        body_text: r.get(11)?,
                    })
                },
            )
            .optional()?;
        Ok(found)
    }

    /// Ends a check in one transaction: adds the notification (at most one per account and
    /// message) and removes the queue row. Rules switched off or edited since they were
    /// evaluated are left out; `payload` receives the names of the ones that remain.
    pub fn finish_rule_check(
        &self,
        message_id: i64,
        matched: Option<(&str, &str, &[RuleRef])>,
        payload: impl FnOnce(&[String]) -> String,
        now_ms: i64,
    ) -> Result<bool, StoreError> {
        let mut conn = self.writer_conn();
        let tx = conn.transaction()?;
        let mut added = false;
        if let Some((account_key, message_key, rules)) = matched {
            let mut names = Vec::new();
            let mut ids = Vec::new();
            for rule in rules {
                let name: Option<String> = tx
                    .query_row(
                        r#"SELECT name FROM notify_rules
                           WHERE id = ?1 AND enabled = 1 AND enabled_at = ?2
                             AND definition_json = ?3"#,
                        params![rule.id, rule.enabled_at, rule.definition_json],
                        |r| r.get(0),
                    )
                    .optional()?;
                if let Some(name) = name {
                    names.push(name);
                    ids.push(rule.id);
                }
            }
            if !names.is_empty() {
                let names_json = serde_json::to_string(&names).unwrap_or_else(|_| "[]".into());
                let ids_json = serde_json::to_string(&ids).unwrap_or_else(|_| "[]".into());
                added = tx.execute(
                    r#"INSERT INTO notify_outbox
                       (account_key, message_key, message_id, rule_names_json, payload_text,
                        state, created_at, updated_at, rule_ids_json)
                       VALUES (?1, ?2, ?3, ?4, ?5, 'pending', ?6, ?6, ?7)
                       ON CONFLICT(account_key, message_key) DO NOTHING"#,
                    params![
                        account_key,
                        message_key,
                        message_id,
                        names_json,
                        payload(&names),
                        now_ms,
                        ids_json
                    ],
                )? > 0;
            }
        }
        tx.execute(
            "DELETE FROM rule_eval_queue WHERE message_id = ?1",
            params![message_id],
        )?;
        tx.commit()?;
        Ok(added)
    }

    /// Schedules another attempt, or parks the row as failed when `next_attempt_at` is `None`.
    pub fn defer_rule_check(
        &self,
        message_id: i64,
        attempts: u32,
        next_attempt_at: Option<i64>,
        error_code: &str,
    ) -> Result<(), StoreError> {
        self.writer_conn().execute(
            r#"UPDATE rule_eval_queue
               SET attempts = ?2,
                   next_attempt_at = COALESCE(?3, next_attempt_at),
                   state = CASE WHEN ?3 IS NULL THEN 'failed' ELSE 'pending' END,
                   error_code = ?4
               WHERE message_id = ?1"#,
            params![message_id, attempts, next_attempt_at, error_code],
        )?;
        Ok(())
    }

    /// Messages that could not be checked after every retry.
    pub fn failed_rule_checks(&self) -> Result<usize, StoreError> {
        let n: i64 = self.reader_conn().query_row(
            "SELECT COUNT(*) FROM rule_eval_queue WHERE state = 'failed'",
            [],
            |r| r.get(0),
        )?;
        Ok(n.max(0) as usize)
    }

    pub fn retry_failed_rule_checks(&self) -> Result<usize, StoreError> {
        let n = self.writer_conn().execute(
            r#"UPDATE rule_eval_queue
               SET state = 'pending', attempts = 0, next_attempt_at = 0, error_code = NULL
               WHERE state = 'failed'"#,
            [],
        )?;
        Ok(n)
    }

    /// Newest notifications first.
    pub fn list_notifications(&self, limit: usize) -> Result<Vec<NotifyEntry>, StoreError> {
        let conn = self.reader_conn();
        let mut stmt = conn.prepare(
            r#"SELECT id, account_key, message_key, message_id, rule_names_json, payload_text,
                      state, attempts, error_code, created_at, updated_at
               FROM notify_outbox ORDER BY created_at DESC, id DESC LIMIT ?1"#,
        )?;
        let rows = stmt.query_map(params![limit as i64], |r| {
            Ok(NotifyEntry {
                id: r.get(0)?,
                account_key: r.get(1)?,
                message_key: r.get(2)?,
                message_id: r.get(3)?,
                rule_names: serde_json::from_str(&r.get::<_, String>(4)?).unwrap_or_default(),
                payload_text: r.get(5)?,
                state: r.get(6)?,
                attempts: r.get(7)?,
                error_code: r.get(8)?,
                created_at: r.get(9)?,
                updated_at: r.get(10)?,
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Alerts not delivered yet, as `(rule id, state, count)` over the whole outbox. Rules are
    /// matched by id, so renaming one keeps its alerts.
    pub fn open_alert_counts(&self) -> Result<Vec<(i64, String, usize)>, StoreError> {
        let conn = self.reader_conn();
        let mut stmt = conn.prepare(
            r#"SELECT j.value, o.state, COUNT(*)
               FROM notify_outbox o, json_each(o.rule_ids_json) j
               WHERE o.state <> 'sent'
               GROUP BY j.value, o.state"#,
        )?;
        let rows = stmt.query_map([], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get::<_, i64>(2)?.max(0) as usize))
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Drops finished notifications last touched before `before_ms`.
    pub fn purge_notifications(&self, before_ms: i64) -> Result<usize, StoreError> {
        let n = self.writer_conn().execute(
            "DELETE FROM notify_outbox WHERE state IN ('sent','failed') AND updated_at < ?1",
            params![before_ms],
        )?;
        Ok(n)
    }
}
