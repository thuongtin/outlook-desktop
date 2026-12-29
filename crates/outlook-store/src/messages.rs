use outlook_core::{
    AttachmentMeta, EmailAddress, Folder, MessageDetail, MessageSummary, search_key,
};
use rusqlite::{OptionalExtension, params};

use crate::schema::{index_message_recipients_conn, upsert_contact_conn};
use crate::store::{Store, StoreError};

#[derive(Debug, Clone)]
pub struct UpsertFolderInput {
    pub account_id: i64,
    pub remote_id: String,
    pub display_name: String,
    pub well_known_role: Option<String>,
    pub unread_count: u32,
    pub total_count: u32,
    pub imap_uidvalidity: Option<u32>,
    pub imap_last_uid: Option<u32>,
}

#[derive(Debug, Clone)]
pub struct NewStoredMessage {
    pub account_id: i64,
    pub folder_id: i64,
    pub remote_id: String,
    pub internet_message_id: String,
    pub received_at: i64,
    pub first_seen_at: i64,
    pub subject: String,
    pub sender_name: String,
    pub sender_email: String,
    pub to_recipients: Vec<EmailAddress>,
    pub cc_recipients: Vec<EmailAddress>,
    pub snippet: String,
    pub otp_code: Option<String>,
    pub priority: String,
    pub is_read: bool,
    pub has_attachments: bool,
    pub size_bytes: usize,
}

#[derive(Default)]
pub struct FolderPageOptions {
    /// Refresh replaces cached metadata. History replays may contain stale flags.
    pub refresh_metadata: bool,
    /// Only the monitored head of an established account competes with a poll.
    pub detect_arrivals: bool,
}

#[derive(Debug, Clone)]
pub struct UpdateMessageBodyInput {
    pub message_id: i64,
    pub to_recipients: Vec<EmailAddress>,
    pub cc_recipients: Vec<EmailAddress>,
    pub body_text: Option<String>,
    pub body_html_sanitized: Option<String>,
    pub raw_headers: Option<String>,
    pub attachments: Vec<AttachmentMeta>,
    pub has_blocked_remote_images: bool,
    pub raw_mime_sha256: String,
    pub size_bytes: usize,
    pub otp_code: Option<String>,
}

impl Store {
    pub fn upsert_folder(&self, f: &UpsertFolderInput, now_ms: i64) -> Result<i64, StoreError> {
        let conn = self.writer_conn();
        conn.execute(
            r#"INSERT INTO folders
               (account_id, remote_id, display_name, well_known_role, unread_count, total_count, imap_uidvalidity, imap_last_uid, updated_at)
               VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
               ON CONFLICT(account_id, remote_id) DO UPDATE SET
                 display_name = excluded.display_name,
                 well_known_role = COALESCE(excluded.well_known_role, folders.well_known_role),
                 unread_count = excluded.unread_count,
                 total_count = excluded.total_count,
                 imap_uidvalidity = COALESCE(excluded.imap_uidvalidity, folders.imap_uidvalidity),
                 imap_last_uid = COALESCE(excluded.imap_last_uid, folders.imap_last_uid),
                 updated_at = excluded.updated_at"#,
            params![
                f.account_id,
                f.remote_id,
                f.display_name,
                f.well_known_role,
                f.unread_count,
                f.total_count,
                f.imap_uidvalidity,
                f.imap_last_uid,
                now_ms
            ],
        )?;
        let id: i64 = conn.query_row(
            "SELECT id FROM folders WHERE account_id = ?1 AND remote_id = ?2",
            params![f.account_id, f.remote_id],
            |r| r.get(0),
        )?;
        Ok(id)
    }

    /// Takes the Junk role away from every folder of the account except `junk_folder_id`.
    pub fn clear_other_junk_roles(
        &self,
        account_id: i64,
        junk_folder_id: i64,
    ) -> Result<(), StoreError> {
        self.writer_conn().execute(
            "UPDATE folders SET well_known_role = NULL
             WHERE account_id = ?1 AND id <> ?2 AND well_known_role = 'junk'",
            params![account_id, junk_folder_id],
        )?;
        Ok(())
    }

    pub fn list_folders(&self, account_id: i64) -> Result<Vec<Folder>, StoreError> {
        let conn = self.reader_conn();
        let mut stmt = conn.prepare(
            r#"SELECT id, account_id, remote_id, display_name, well_known_role,
                      unread_count, total_count, imap_uidvalidity, imap_last_uid, updated_at
               FROM folders WHERE account_id = ?1
               ORDER BY CASE well_known_role WHEN 'inbox' THEN 0 WHEN 'junk' THEN 1 ELSE 2 END, display_name ASC"#,
        )?;
        let rows = stmt.query_map(params![account_id], |r| {
            Ok(Folder {
                id: r.get(0)?,
                account_id: r.get(1)?,
                remote_id: r.get(2)?,
                display_name: r.get(3)?,
                well_known_role: r.get(4)?,
                unread_count: r.get(5)?,
                total_count: r.get(6)?,
                imap_uidvalidity: r.get(7)?,
                imap_last_uid: r.get(8)?,
                updated_at: r.get(9)?,
            })
        })?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    pub fn get_folder_by_remote_id(
        &self,
        account_id: i64,
        remote_id: &str,
    ) -> Result<Option<Folder>, StoreError> {
        let conn = self.reader_conn();
        conn.query_row(
            r#"SELECT id, account_id, remote_id, display_name, well_known_role,
                      unread_count, total_count, imap_uidvalidity, imap_last_uid, updated_at
               FROM folders WHERE account_id = ?1 AND remote_id = ?2"#,
            params![account_id, remote_id],
            |r| {
                Ok(Folder {
                    id: r.get(0)?,
                    account_id: r.get(1)?,
                    remote_id: r.get(2)?,
                    display_name: r.get(3)?,
                    well_known_role: r.get(4)?,
                    unread_count: r.get(5)?,
                    total_count: r.get(6)?,
                    imap_uidvalidity: r.get(7)?,
                    imap_last_uid: r.get(8)?,
                    updated_at: r.get(9)?,
                })
            },
        )
        .optional()
        .map_err(Into::into)
    }

    /// Inserts an unseen message or refreshes mutable metadata on conflict.
    /// Returns `true` only when a new message row was inserted.
    pub fn upsert_message(&self, m: &NewStoredMessage) -> Result<bool, StoreError> {
        self.upsert_message_with_options(m, false)
    }

    /// Inserts an unseen message or refreshes mutable metadata on conflict while
    /// preserving the existing `folder_id` when `preserve_existing_folder` is true.
    pub fn upsert_message_with_options(
        &self,
        m: &NewStoredMessage,
        preserve_existing_folder: bool,
    ) -> Result<bool, StoreError> {
        Self::upsert_message_conn(&self.writer_conn(), m, preserve_existing_folder)
    }

    /// A continuation has no live arrivals, even when it replays a cached row.
    pub fn store_history_page(&self, messages: &[NewStoredMessage]) -> Result<usize, StoreError> {
        self.store_folder_page(messages, FolderPageOptions::default())
            .map(|(count, _)| count)
    }

    /// Like a poll, only the writer inserting a new remote ID owns its notice.
    /// Return indices after commit, keeping existing pending rule work intact.
    pub fn store_folder_page(
        &self,
        messages: &[NewStoredMessage],
        options: FolderPageOptions,
    ) -> Result<(usize, Vec<usize>), StoreError> {
        let mut conn = self.writer_conn();
        let tx = conn.transaction()?;
        let mut inserted = 0;
        let mut arrivals = Vec::new();
        // A resumed history scan can replay the whole cache. Its stale flags
        // must not undo a read or overwrite richer metadata. Still reconcile
        // messages previously seen in another folder (including __search__).
        let mut cached = tx.prepare(
            "SELECT id, folder_id, EXISTS(SELECT 1 FROM rule_eval_queue WHERE message_id = m.id)
             FROM messages m WHERE account_id = ?1 AND remote_id = ?2",
        )?;
        for (index, m) in messages.iter().enumerate() {
            if let Some((id, folder, pending)) = cached
                .query_row(params![m.account_id, m.remote_id], |r| {
                    Ok((
                        r.get::<_, i64>(0)?,
                        r.get::<_, i64>(1)?,
                        r.get::<_, bool>(2)?,
                    ))
                })
                .optional()?
            {
                if options.refresh_metadata {
                    Self::upsert_message_conn(&tx, m, false)?;
                } else if folder != m.folder_id {
                    tx.execute(
                        "UPDATE messages SET folder_id = ?1 WHERE id = ?2",
                        params![m.folder_id, id],
                    )?;
                }
                // Moving a cached row into Inbox can itself fire a trigger.
                if folder != m.folder_id && !options.detect_arrivals && !pending {
                    tx.execute("DELETE FROM rule_eval_queue WHERE message_id = ?1", [id])?;
                }
                continue;
            }
            if Self::upsert_message_conn(&tx, m, false)? {
                if options.detect_arrivals {
                    arrivals.push(index);
                } else {
                    tx.execute(
                        "DELETE FROM rule_eval_queue WHERE message_id =
                         (SELECT id FROM messages WHERE account_id = ?1 AND remote_id = ?2)",
                        params![m.account_id, m.remote_id],
                    )?;
                }
                inserted += 1;
            }
        }
        drop(cached);
        tx.commit()?;
        Ok((inserted, arrivals))
    }

    fn upsert_message_conn(
        conn: &rusqlite::Connection,
        m: &NewStoredMessage,
        preserve_existing_folder: bool,
    ) -> Result<bool, StoreError> {
        let to_json = serde_json::to_string(&m.to_recipients).unwrap_or_else(|_| "[]".into());
        let cc_json = serde_json::to_string(&m.cc_recipients).unwrap_or_else(|_| "[]".into());
        let folded = search_key(&[
            &m.subject,
            &m.sender_name,
            &m.sender_email,
            &m.snippet,
            m.otp_code.as_deref().unwrap_or(""),
        ]);

        let inserted = conn.execute(
            r#"INSERT INTO messages
               (account_id, folder_id, remote_id, internet_message_id, received_at, first_seen_at,
                subject, sender_name, sender_email, to_recipients_json, cc_recipients_json,
                snippet, size_bytes, otp_code, priority, is_read, has_attachments, folded_search_text)
               VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18)
               ON CONFLICT(account_id, remote_id) DO NOTHING"#,
            params![
                m.account_id,
                m.folder_id,
                m.remote_id,
                m.internet_message_id,
                m.received_at,
                m.first_seen_at,
                m.subject,
                m.sender_name,
                m.sender_email,
                to_json,
                cc_json,
                m.snippet,
                m.size_bytes as i64,
                m.otp_code,
                m.priority,
                i32::from(m.is_read),
                i32::from(m.has_attachments),
                folded
            ],
        )?;
        if inserted > 0 {
            let msg_id = conn.last_insert_rowid();
            upsert_contact_conn(
                conn,
                &m.sender_email,
                &m.sender_name,
                "sender",
                m.received_at,
                1,
            )?;
            let mut all_rcpts = m.to_recipients.clone();
            all_rcpts.extend(m.cc_recipients.iter().cloned());
            index_message_recipients_conn(conn, msg_id, &all_rcpts, m.received_at)?;
            return Ok(true);
        }

        conn.execute(
            r#"UPDATE messages
               SET folder_id = CASE WHEN ?13 != 0 THEN folder_id ELSE ?1 END,
                   subject = ?2,
                   sender_name = ?3,
                   sender_email = ?4,
                   snippet = ?5,
                   otp_code = COALESCE(?6, otp_code),
                   priority = ?7,
                   is_read = ?8,
                   has_attachments = CASE
                     WHEN raw_mime_sha256 IS NOT NULL THEN has_attachments
                     ELSE MAX(has_attachments, ?9)
                   END,
                   folded_search_text = CASE
                     WHEN body_text IS NULL THEN ?10
                     ELSE folded_search_text
                   END
               WHERE account_id = ?11 AND remote_id = ?12"#,
            params![
                m.folder_id,
                m.subject,
                m.sender_name,
                m.sender_email,
                m.snippet,
                m.otp_code,
                m.priority,
                i32::from(m.is_read),
                i32::from(m.has_attachments),
                folded,
                m.account_id,
                m.remote_id,
                i32::from(preserve_existing_folder)
            ],
        )?;
        upsert_contact_conn(
            conn,
            &m.sender_email,
            &m.sender_name,
            "sender",
            m.received_at,
            0,
        )?;
        if let Some(msg_id) = conn
            .query_row(
                "SELECT id FROM messages WHERE account_id = ?1 AND remote_id = ?2",
                params![m.account_id, m.remote_id],
                |r| r.get::<_, i64>(0),
            )
            .optional()?
        {
            let mut all_rcpts = m.to_recipients.clone();
            all_rcpts.extend(m.cc_recipients.iter().cloned());
            if !all_rcpts.is_empty() {
                index_message_recipients_conn(conn, msg_id, &all_rcpts, m.received_at)?;
            }
        }
        Ok(false)
    }

    /// Checks whether this alternate remote ID represents a message already in the cache.
    /// Copies in Junk do not count: nothing was announced for them.
    pub fn has_earlier_message_copy(
        &self,
        account_id: i64,
        remote_id: &str,
        internet_message_id: &str,
    ) -> Result<bool, StoreError> {
        let internet_message_id = internet_message_id.trim();
        if internet_message_id.is_empty() {
            return Ok(false);
        }
        self.writer_conn()
            .query_row(
                "SELECT EXISTS (
                     SELECT 1 FROM messages m
                     JOIN folders f ON f.id = m.folder_id
                     WHERE m.account_id = ?1
                       AND f.well_known_role IS NOT 'junk'
                       AND TRIM(m.internet_message_id) <> ''
                       AND TRIM(m.internet_message_id) = ?3
                       AND m.id < (SELECT id FROM messages WHERE account_id = ?1 AND remote_id = ?2)
                 )",
                params![account_id, remote_id, internet_message_id],
                |row| row.get(0),
            )
            .map_err(Into::into)
    }

    pub fn update_message_body(&self, input: &UpdateMessageBodyInput) -> Result<(), StoreError> {
        let conn = self.writer_conn();
        let to_json = serde_json::to_string(&input.to_recipients).unwrap_or_else(|_| "[]".into());
        let cc_json = serde_json::to_string(&input.cc_recipients).unwrap_or_else(|_| "[]".into());
        let att_json = serde_json::to_string(&input.attachments).unwrap_or_else(|_| "[]".into());

        let (subject, sender_name, sender_email, snippet, received_at): (
            String,
            String,
            String,
            String,
            i64,
        ) = conn.query_row(
            "SELECT subject, sender_name, sender_email, snippet, received_at FROM messages WHERE id = ?1",
            params![input.message_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
        )?;
        let folded = search_key(&[
            &subject,
            &sender_name,
            &sender_email,
            &snippet,
            input.body_text.as_deref().unwrap_or(""),
            input.otp_code.as_deref().unwrap_or(""),
        ]);

        conn.execute(
            r#"UPDATE messages
               SET to_recipients_json = ?1,
                   cc_recipients_json = ?2,
                   body_text = ?3,
                   body_html_sanitized = ?4,
                   raw_headers = ?5,
                   attachments_json = ?6,
                   has_attachments = ?7,
                   has_blocked_remote_images = ?8,
                   raw_mime_sha256 = ?9,
                   size_bytes = ?10,
                   otp_code = COALESCE(?11, otp_code),
                   folded_search_text = ?12
               WHERE id = ?13"#,
            params![
                to_json,
                cc_json,
                input.body_text,
                input.body_html_sanitized,
                input.raw_headers,
                att_json,
                i32::from(!input.attachments.is_empty()),
                i32::from(input.has_blocked_remote_images),
                input.raw_mime_sha256,
                input.size_bytes as i64,
                input.otp_code,
                folded,
                input.message_id
            ],
        )?;
        let mut all_rcpts = input.to_recipients.clone();
        all_rcpts.extend(input.cc_recipients.iter().cloned());
        if !all_rcpts.is_empty() {
            index_message_recipients_conn(&conn, input.message_id, &all_rcpts, received_at)?;
        }
        Ok(())
    }

    pub fn list_messages(
        &self,
        account_id: Option<i64>,
        folder_id: Option<i64>,
        otp_only: bool,
        limit: usize,
    ) -> Result<Vec<MessageSummary>, StoreError> {
        self.list_message_page(account_id, folder_id, otp_only, false, None, limit)
    }

    /// The pair matches the SQL ordering. New arrivals cannot move the
    /// boundary as they would with OFFSET, even when timestamps tie.
    pub fn list_message_page(
        &self,
        account_id: Option<i64>,
        folder_id: Option<i64>,
        otp_only: bool,
        inbox_only: bool,
        before: Option<(i64, i64)>,
        limit: usize,
    ) -> Result<Vec<MessageSummary>, StoreError> {
        let conn = self.reader_conn();
        let capped = limit.clamp(1, 500) as i64;
        let mut sql = String::from(
            r#"SELECT m.id, m.account_id, a.email, m.folder_id, m.remote_id, m.internet_message_id,
                      m.received_at, m.first_seen_at, m.subject, m.sender_name, m.sender_email,
                      m.snippet, m.otp_code, m.priority, m.is_read, m.has_attachments,
                      m.size_bytes, m.body_text IS NOT NULL OR m.body_html_sanitized IS NOT NULL
               FROM messages m
               JOIN accounts a ON a.id = m.account_id
               WHERE 1=1"#,
        );
        let mut bind: Vec<rusqlite::types::Value> = Vec::new();
        if let Some(aid) = account_id {
            sql.push_str(" AND m.account_id = ?");
            bind.push(aid.into());
        }
        if let Some(fid) = folder_id {
            sql.push_str(" AND m.folder_id = ?");
            bind.push(fid.into());
        }
        if inbox_only {
            sql.push_str(
                " AND m.folder_id IN (SELECT id FROM folders WHERE well_known_role = 'inbox')",
            );
        }
        if let Some((received_at, id)) = before {
            sql.push_str(" AND (m.received_at, m.id) < (?, ?)");
            bind.push(received_at.into());
            bind.push(id.into());
        }
        if otp_only {
            sql.push_str(" AND (m.otp_code IS NOT NULL OR m.priority = 'high')");
        }
        sql.push_str(" ORDER BY m.received_at DESC, m.id DESC LIMIT ?");
        bind.push(capped.into());

        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(rusqlite::params_from_iter(bind), map_message_summary_row)?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    pub fn get_message_detail(&self, message_id: i64) -> Result<Option<MessageDetail>, StoreError> {
        let conn = self.reader_conn();
        conn.query_row(
            r#"SELECT m.id, m.account_id, a.email, m.folder_id, m.remote_id, m.internet_message_id,
                      m.received_at, m.first_seen_at, m.subject, m.sender_name, m.sender_email,
                      m.snippet, m.otp_code, m.priority, m.is_read, m.has_attachments,
                      m.size_bytes, m.body_text IS NOT NULL OR m.body_html_sanitized IS NOT NULL,
                      m.to_recipients_json, m.cc_recipients_json, m.body_text, m.body_html_sanitized,
                      m.raw_headers, m.attachments_json, m.has_blocked_remote_images
               FROM messages m
               JOIN accounts a ON a.id = m.account_id
               WHERE m.id = ?1"#,
            params![message_id],
            |r| {
                let summary = map_message_summary_row(r)?;
                let to_json: String = r.get(18)?;
                let cc_json: String = r.get(19)?;
                let att_json: String = r.get(23)?;
                Ok(MessageDetail {
                    summary,
                    to: serde_json::from_str(&to_json).unwrap_or_default(),
                    cc: serde_json::from_str(&cc_json).unwrap_or_default(),
                    body_text: r.get(20)?,
                    body_html_sanitized: r.get(21)?,
                    raw_headers: r.get(22)?,
                    attachments: serde_json::from_str(&att_json).unwrap_or_default(),
                    has_blocked_remote_images: r.get::<_, i32>(24)? != 0,
                })
            },
        )
        .optional()
        .map_err(Into::into)
    }

    /// Loads stored message summaries for an explicit list of `(account_id, remote_id)` hits,
    /// preserving server search matches whose body has not yet been downloaded locally.
    pub fn get_messages_by_remote_ids(
        &self,
        account_id: i64,
        remote_ids: &[String],
    ) -> Result<Vec<MessageSummary>, StoreError> {
        if remote_ids.is_empty() {
            return Ok(Vec::new());
        }
        let conn = self.reader_conn();
        let placeholders = vec!["?"; remote_ids.len()].join(", ");
        let sql = format!(
            r#"SELECT m.id, m.account_id, a.email, m.folder_id, m.remote_id, m.internet_message_id,
                      m.received_at, m.first_seen_at, m.subject, m.sender_name, m.sender_email,
                      m.snippet, m.otp_code, m.priority, m.is_read, m.has_attachments,
                      m.size_bytes, m.body_text IS NOT NULL OR m.body_html_sanitized IS NOT NULL
               FROM messages m
               JOIN accounts a ON a.id = m.account_id
               WHERE m.account_id = ? AND m.remote_id IN ({placeholders})
               ORDER BY m.received_at DESC, m.id DESC"#
        );
        let mut bind: Vec<rusqlite::types::Value> = Vec::with_capacity(remote_ids.len() + 1);
        bind.push(account_id.into());
        for rid in remote_ids {
            bind.push(rid.clone().into());
        }
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(rusqlite::params_from_iter(bind), map_message_summary_row)?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    /// Newest mail the notification rules look at: Inbox and Junk, across all accounts.
    pub fn list_rule_scope_messages(
        &self,
        limit: usize,
    ) -> Result<Vec<MessageSummary>, StoreError> {
        let conn = self.reader_conn();
        let mut stmt = conn.prepare(
            r#"SELECT m.id, m.account_id, a.email, m.folder_id, m.remote_id, m.internet_message_id,
                      m.received_at, m.first_seen_at, m.subject, m.sender_name, m.sender_email,
                      m.snippet, m.otp_code, m.priority, m.is_read, m.has_attachments,
                      m.size_bytes, m.body_text IS NOT NULL OR m.body_html_sanitized IS NOT NULL
               FROM messages m
               JOIN accounts a ON a.id = m.account_id
               JOIN folders f ON f.id = m.folder_id
               WHERE f.well_known_role IN ('inbox', 'junk')
               ORDER BY m.received_at DESC, m.id DESC
               LIMIT ?1"#,
        )?;
        let rows = stmt.query_map(params![limit.clamp(1, 500) as i64], map_message_summary_row)?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Lists messages strictly from folders with `well_known_role = 'inbox'` across all accounts.
    pub fn list_unified_inbox_messages(
        &self,
        otp_only: bool,
        limit: usize,
    ) -> Result<Vec<MessageSummary>, StoreError> {
        self.list_message_page(None, None, otp_only, true, None, limit)
    }
}

pub(crate) fn map_message_summary_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<MessageSummary> {
    Ok(MessageSummary {
        id: r.get(0)?,
        account_id: r.get(1)?,
        account_email: r.get(2)?,
        folder_id: r.get(3)?,
        remote_id: r.get(4)?,
        internet_message_id: r.get(5)?,
        received_at: r.get(6)?,
        first_seen_at: r.get(7)?,
        subject: r.get(8)?,
        sender_name: r.get(9)?,
        sender_email: r.get(10)?,
        snippet: r.get(11)?,
        otp_code: r.get(12)?,
        priority: r.get(13)?,
        is_read: r.get::<_, i32>(14)? != 0,
        has_attachments: r.get::<_, i32>(15)? != 0,
        size_bytes: r.get::<_, i64>(16)?.max(0) as usize,
        has_cached_body: r.get::<_, i32>(17)? != 0,
    })
}
