use outlook_core::{MessageSummary, SearchQuery, parse_search_query, search_key};
use rusqlite::params;
use serde::{Deserialize, Serialize};

use crate::messages::map_message_summary_row;
use crate::store::{Store, StoreError};

const MAX_RECENT_SEARCHES: i64 = 25;
const MAX_PALETTE_RECENTS: i64 = 20;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ContactRole {
    Sender,
    Recipient,
    Any,
}

impl ContactRole {
    fn as_db_filter(self) -> Option<&'static str> {
        match self {
            Self::Sender => Some("sender"),
            Self::Recipient => Some("recipient"),
            Self::Any => None,
        }
    }

    fn from_db_str(raw: &str) -> Self {
        match raw {
            "recipient" => Self::Recipient,
            _ => Self::Sender,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContactSuggestion {
    pub email: String,
    pub display_name: String,
    pub role: ContactRole,
    pub message_count: u64,
    pub last_seen_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecentSearch {
    pub query: String,
    pub used_count: u64,
    pub last_used: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PaletteRecent {
    pub item_key: String,
    pub used_count: u64,
    pub last_used: i64,
}

impl Store {
    /// Indexed full-text + structured operator search powered by bundled SQLite FTS5.
    ///
    /// Supports all 10 query operators:
    /// `from:`, `to:`, `subject:`, `has:attachment`, `is:unread`, `has:otp`,
    /// `account:`, `folder:`, `before:`, `after:`, combined with free-text FTS5 terms.
    pub fn search_messages_fts(
        &self,
        query: &SearchQuery,
    ) -> Result<Vec<MessageSummary>, StoreError> {
        let conn = self.reader_conn();
        let limit = if query.limit == 0 {
            100
        } else {
            query.limit.clamp(1, 500)
        } as i64;

        let parsed = parse_search_query(&query.text);
        let free_text_joined = parsed.free_text_joined();
        let fts_expr = build_fts_query(&free_text_joined);

        let mut sql = String::new();
        let mut bind: Vec<rusqlite::types::Value> = Vec::new();
        let need_folder_join = !parsed.folder.is_empty();

        if let Some(expr) = fts_expr {
            sql.push_str(
                r#"SELECT m.id, m.account_id, a.email, m.folder_id, m.remote_id, m.internet_message_id,
                          m.received_at, m.first_seen_at, m.subject, m.sender_name, m.sender_email,
                          m.snippet, m.otp_code, m.priority, m.is_read, m.has_attachments,
                          m.size_bytes, m.body_text IS NOT NULL OR m.body_html_sanitized IS NOT NULL
                   FROM messages_fts f
                   JOIN messages m ON m.id = f.rowid
                   JOIN accounts a ON a.id = m.account_id"#,
            );
            if need_folder_join {
                sql.push_str(" JOIN folders fl ON fl.id = m.folder_id");
            }
            sql.push_str(" WHERE messages_fts MATCH ?");
            bind.push(expr.into());
        } else {
            sql.push_str(
                r#"SELECT m.id, m.account_id, a.email, m.folder_id, m.remote_id, m.internet_message_id,
                          m.received_at, m.first_seen_at, m.subject, m.sender_name, m.sender_email,
                          m.snippet, m.otp_code, m.priority, m.is_read, m.has_attachments,
                          m.size_bytes, m.body_text IS NOT NULL OR m.body_html_sanitized IS NOT NULL
                   FROM messages m
                   JOIN accounts a ON a.id = m.account_id"#,
            );
            if need_folder_join {
                sql.push_str(" JOIN folders fl ON fl.id = m.folder_id");
            }
            sql.push_str(" WHERE 1=1");
        }

        if let Some(aid) = query.account_id {
            sql.push_str(" AND m.account_id = ?");
            bind.push(aid.into());
        }
        if let Some(fid) = query.folder_id {
            sql.push_str(" AND m.folder_id = ?");
            bind.push(fid.into());
        }
        if query.otp_only || parsed.has_otp {
            sql.push_str(" AND (m.otp_code IS NOT NULL OR m.priority = 'high')");
        }
        if query.unread_only || parsed.is_unread {
            sql.push_str(" AND m.is_read = 0");
        }
        if query.has_attachments || parsed.has_attachment {
            sql.push_str(" AND m.has_attachments = 1");
        }

        for from_val in &parsed.from {
            let pat = like_contains(from_val);
            sql.push_str(
                " AND (LOWER(m.sender_email) LIKE ? ESCAPE '\\' OR LOWER(m.sender_name) LIKE ? ESCAPE '\\')",
            );
            bind.push(pat.clone().into());
            bind.push(pat.into());
        }

        for to_val in &parsed.to {
            let pat = like_contains(to_val);
            sql.push_str(
                " AND EXISTS (SELECT 1 FROM message_recipients mr WHERE mr.message_id = m.id AND (LOWER(mr.email) LIKE ? ESCAPE '\\' OR LOWER(mr.name) LIKE ? ESCAPE '\\'))",
            );
            bind.push(pat.clone().into());
            bind.push(pat.into());
        }

        for subj_val in &parsed.subject {
            let pat = like_contains(subj_val);
            sql.push_str(" AND LOWER(m.subject) LIKE ? ESCAPE '\\'");
            bind.push(pat.into());
        }

        for acct_val in &parsed.account {
            let pat = like_contains(acct_val);
            sql.push_str(" AND LOWER(a.email) LIKE ? ESCAPE '\\'");
            bind.push(pat.into());
        }

        for folder_val in &parsed.folder {
            let pat = like_contains(folder_val);
            sql.push_str(
                " AND (LOWER(fl.display_name) LIKE ? ESCAPE '\\' OR LOWER(COALESCE(fl.well_known_role, '')) LIKE ? ESCAPE '\\')",
            );
            bind.push(pat.clone().into());
            bind.push(pat.into());
        }

        if let Some(before) = parsed.before {
            sql.push_str(" AND m.received_at < ?");
            bind.push(before.start_of_day_utc_ms().into());
        }
        if let Some(after) = parsed.after {
            sql.push_str(" AND m.received_at >= ?");
            bind.push(after.start_of_day_utc_ms().into());
        }

        sql.push_str(" ORDER BY m.received_at DESC, m.id DESC LIMIT ?");
        bind.push(limit.into());

        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(rusqlite::params_from_iter(bind), map_message_summary_row)?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    /// Evaluates all structured search operators and query flags against an explicit set of
    /// stored message IDs (used to filter merged remote server-search hits identically to local search).
    pub fn filter_message_ids_matching_query(
        &self,
        ids: &[i64],
        query: &SearchQuery,
    ) -> Result<std::collections::HashSet<i64>, StoreError> {
        if ids.is_empty() {
            return Ok(std::collections::HashSet::new());
        }
        let conn = self.reader_conn();
        let parsed = parse_search_query(&query.text);
        let placeholders = vec!["?"; ids.len()].join(", ");
        let need_folder_join = !parsed.folder.is_empty();

        let mut sql =
            String::from("SELECT m.id FROM messages m JOIN accounts a ON a.id = m.account_id");
        if need_folder_join {
            sql.push_str(" JOIN folders fl ON fl.id = m.folder_id");
        }
        sql.push_str(&format!(" WHERE m.id IN ({placeholders})"));

        let mut bind: Vec<rusqlite::types::Value> = ids
            .iter()
            .copied()
            .map(rusqlite::types::Value::from)
            .collect();

        if let Some(aid) = query.account_id {
            sql.push_str(" AND m.account_id = ?");
            bind.push(aid.into());
        }
        if let Some(fid) = query.folder_id {
            sql.push_str(" AND m.folder_id = ?");
            bind.push(fid.into());
        }
        if query.otp_only || parsed.has_otp {
            sql.push_str(" AND (m.otp_code IS NOT NULL OR m.priority = 'high')");
        }
        if query.unread_only || parsed.is_unread {
            sql.push_str(" AND m.is_read = 0");
        }
        if query.has_attachments || parsed.has_attachment {
            sql.push_str(" AND m.has_attachments = 1");
        }
        for from_val in &parsed.from {
            let pat = like_contains(from_val);
            sql.push_str(
                " AND (LOWER(m.sender_email) LIKE ? ESCAPE '\\' OR LOWER(m.sender_name) LIKE ? ESCAPE '\\')",
            );
            bind.push(pat.clone().into());
            bind.push(pat.into());
        }
        for to_val in &parsed.to {
            let pat = like_contains(to_val);
            sql.push_str(
                " AND EXISTS (SELECT 1 FROM message_recipients mr WHERE mr.message_id = m.id AND (LOWER(mr.email) LIKE ? ESCAPE '\\' OR LOWER(mr.name) LIKE ? ESCAPE '\\'))",
            );
            bind.push(pat.clone().into());
            bind.push(pat.into());
        }
        for subj_val in &parsed.subject {
            let pat = like_contains(subj_val);
            sql.push_str(" AND LOWER(m.subject) LIKE ? ESCAPE '\\'");
            bind.push(pat.into());
        }
        for acct_val in &parsed.account {
            let pat = like_contains(acct_val);
            sql.push_str(" AND LOWER(a.email) LIKE ? ESCAPE '\\'");
            bind.push(pat.into());
        }
        for folder_val in &parsed.folder {
            let pat = like_contains(folder_val);
            sql.push_str(
                " AND (LOWER(fl.display_name) LIKE ? ESCAPE '\\' OR LOWER(COALESCE(fl.well_known_role, '')) LIKE ? ESCAPE '\\')",
            );
            bind.push(pat.clone().into());
            bind.push(pat.into());
        }
        if let Some(before) = parsed.before {
            sql.push_str(" AND m.received_at < ?");
            bind.push(before.start_of_day_utc_ms().into());
        }
        if let Some(after) = parsed.after {
            sql.push_str(" AND m.received_at >= ?");
            bind.push(after.start_of_day_utc_ms().into());
        }

        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(rusqlite::params_from_iter(bind), |r| r.get::<_, i64>(0))?;
        let mut out = std::collections::HashSet::new();
        for r in rows {
            out.insert(r?);
        }
        Ok(out)
    }

    /// Indexed sender/recipient autocomplete backed by `contact_index`.
    ///
    /// Uses B-tree range lookups (`idx_contact_index_role_email`, `idx_contact_index_role_name`,
    /// `idx_contact_index_role_rank`) so completion stays sub-millisecond even with 100k+ messages.
    pub fn suggest_contacts(
        &self,
        role: ContactRole,
        prefix: &str,
        limit: usize,
    ) -> Result<Vec<ContactSuggestion>, StoreError> {
        let conn = self.reader_conn();
        let capped = limit.clamp(1, 50);
        let q = prefix.trim().to_ascii_lowercase();
        let mut out: Vec<ContactSuggestion> = Vec::with_capacity(capped);
        let mut seen = std::collections::HashSet::<(String, String)>::new();

        if q.is_empty() {
            if let Some(role_str) = role.as_db_filter() {
                let mut stmt = conn.prepare(
                    r#"SELECT email, display_name, role, message_count, last_seen_at
                       FROM contact_index
                       WHERE role = ?1
                       ORDER BY message_count DESC, last_seen_at DESC
                       LIMIT ?2"#,
                )?;
                let rows = stmt.query_map(params![role_str, capped as i64], map_contact_row)?;
                for row in rows {
                    out.push(row?);
                }
            } else {
                let mut stmt = conn.prepare(
                    r#"SELECT email, display_name, role, message_count, last_seen_at
                       FROM contact_index
                       ORDER BY message_count DESC, last_seen_at DESC
                       LIMIT ?1"#,
                )?;
                let rows = stmt.query_map(params![capped as i64], map_contact_row)?;
                for row in rows {
                    out.push(row?);
                }
            }
            return Ok(out);
        }

        // Phase 1: B-tree range prefix match on email (uses idx_contact_index_role_email).
        if let Some(upper) = prefix_upper_bound(&q) {
            let rows = query_contact_range(&conn, role, "email", &q, &upper, capped)?;
            for item in rows {
                let key = (item.email.to_ascii_lowercase(), format!("{:?}", item.role));
                if seen.insert(key) {
                    out.push(item);
                    if out.len() >= capped {
                        return Ok(out);
                    }
                }
            }

            // Phase 2: B-tree range prefix match on display_name (uses idx_contact_index_role_name).
            let rem = capped - out.len();
            let name_rows = query_contact_range(&conn, role, "display_name", &q, &upper, rem)?;
            for item in name_rows {
                let key = (item.email.to_ascii_lowercase(), format!("{:?}", item.role));
                if seen.insert(key) {
                    out.push(item);
                    if out.len() >= capped {
                        return Ok(out);
                    }
                }
            }
        }

        // Phase 3: Domain/substring fallback over compact deduplicated contact_index.
        let rem = capped - out.len();
        if rem > 0 {
            let pat = like_contains(&q);
            let mut sql = String::from(
                r#"SELECT email, display_name, role, message_count, last_seen_at
                   FROM contact_index
                   WHERE (LOWER(email) LIKE ?1 ESCAPE '\' OR LOWER(display_name) LIKE ?1 ESCAPE '\')"#,
            );
            let mut bind: Vec<rusqlite::types::Value> = vec![pat.into()];
            if let Some(role_str) = role.as_db_filter() {
                sql.push_str(" AND role = ?");
                bind.push(role_str.to_owned().into());
            }
            sql.push_str(" ORDER BY message_count DESC, last_seen_at DESC LIMIT ?");
            bind.push(((rem + out.len()) as i64).into());

            let mut stmt = conn.prepare(&sql)?;
            let rows = stmt.query_map(rusqlite::params_from_iter(bind), map_contact_row)?;
            for row in rows {
                let item = row?;
                let key = (item.email.to_ascii_lowercase(), format!("{:?}", item.role));
                if seen.insert(key) {
                    out.push(item);
                    if out.len() >= capped {
                        break;
                    }
                }
            }
        }

        Ok(out)
    }

    /// Lists distinct folder names (for `folder:` autocomplete).
    pub fn suggest_folder_names(
        &self,
        account_id: Option<i64>,
        prefix: &str,
        limit: usize,
    ) -> Result<Vec<String>, StoreError> {
        let conn = self.reader_conn();
        let capped = limit.clamp(1, 30) as i64;
        let q = prefix.trim().to_ascii_lowercase();
        let mut sql = String::from("SELECT DISTINCT display_name FROM folders WHERE 1=1");
        let mut bind: Vec<rusqlite::types::Value> = Vec::new();
        if let Some(aid) = account_id {
            sql.push_str(" AND account_id = ?");
            bind.push(aid.into());
        }
        if !q.is_empty() {
            let pat = like_contains(&q);
            sql.push_str(
                " AND (LOWER(display_name) LIKE ? ESCAPE '\\' OR LOWER(COALESCE(well_known_role, '')) LIKE ? ESCAPE '\\')",
            );
            bind.push(pat.clone().into());
            bind.push(pat.into());
        }
        sql.push_str(" ORDER BY display_name ASC LIMIT ?");
        bind.push(capped.into());

        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(rusqlite::params_from_iter(bind), |r| r.get::<_, String>(0))?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    pub fn record_recent_search(&self, query: &str, now_ms: i64) -> Result<(), StoreError> {
        let trimmed = query.trim();
        if trimmed.is_empty() {
            return Ok(());
        }
        let conn = self.writer_conn();
        conn.execute(
            r#"INSERT INTO recent_searches (query, used_count, last_used)
               VALUES (?1, 1, ?2)
               ON CONFLICT(query) DO UPDATE SET
                 used_count = recent_searches.used_count + 1,
                 last_used = excluded.last_used"#,
            params![trimmed, now_ms],
        )?;
        conn.execute(
            r#"DELETE FROM recent_searches
               WHERE query NOT IN (
                 SELECT query FROM recent_searches ORDER BY last_used DESC LIMIT ?1
               )"#,
            params![MAX_RECENT_SEARCHES],
        )?;
        Ok(())
    }

    pub fn list_recent_searches(
        &self,
        prefix: &str,
        limit: usize,
    ) -> Result<Vec<RecentSearch>, StoreError> {
        let conn = self.reader_conn();
        let capped = limit.clamp(1, 50) as i64;
        let q = prefix.trim().to_ascii_lowercase();
        let mut out = Vec::new();
        if q.is_empty() {
            let mut stmt = conn.prepare(
                "SELECT query, used_count, last_used FROM recent_searches ORDER BY last_used DESC LIMIT ?1",
            )?;
            let rows = stmt.query_map(params![capped], map_recent_search_row)?;
            for r in rows {
                out.push(r?);
            }
        } else {
            let pat = like_contains(&q);
            let mut stmt = conn.prepare(
                r#"SELECT query, used_count, last_used
                   FROM recent_searches
                   WHERE LOWER(query) LIKE ?1 ESCAPE '\'
                   ORDER BY last_used DESC
                   LIMIT ?2"#,
            )?;
            let rows = stmt.query_map(params![pat, capped], map_recent_search_row)?;
            for r in rows {
                out.push(r?);
            }
        }
        Ok(out)
    }

    pub fn delete_recent_search(&self, query: &str) -> Result<(), StoreError> {
        let conn = self.writer_conn();
        conn.execute(
            "DELETE FROM recent_searches WHERE query = ?1",
            params![query],
        )?;
        Ok(())
    }

    pub fn clear_recent_searches(&self) -> Result<(), StoreError> {
        let conn = self.writer_conn();
        conn.execute("DELETE FROM recent_searches", [])?;
        Ok(())
    }

    pub fn record_palette_recent(&self, item_key: &str, now_ms: i64) -> Result<(), StoreError> {
        let trimmed = item_key.trim();
        if trimmed.is_empty() {
            return Ok(());
        }
        let conn = self.writer_conn();
        conn.execute(
            r#"INSERT INTO palette_recents (item_key, used_count, last_used)
               VALUES (?1, 1, ?2)
               ON CONFLICT(item_key) DO UPDATE SET
                 used_count = palette_recents.used_count + 1,
                 last_used = excluded.last_used"#,
            params![trimmed, now_ms],
        )?;
        conn.execute(
            r#"DELETE FROM palette_recents
               WHERE item_key NOT IN (
                 SELECT item_key FROM palette_recents ORDER BY last_used DESC LIMIT ?1
               )"#,
            params![MAX_PALETTE_RECENTS],
        )?;
        Ok(())
    }

    pub fn list_palette_recents(&self, limit: usize) -> Result<Vec<PaletteRecent>, StoreError> {
        let conn = self.reader_conn();
        let capped = limit.clamp(1, 50) as i64;
        let mut stmt = conn.prepare(
            "SELECT item_key, used_count, last_used FROM palette_recents ORDER BY last_used DESC LIMIT ?1",
        )?;
        let rows = stmt.query_map(params![capped], |r| {
            Ok(PaletteRecent {
                item_key: r.get(0)?,
                used_count: r.get::<_, i64>(1)?.max(0) as u64,
                last_used: r.get(2)?,
            })
        })?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    pub fn clear_palette_recents(&self) -> Result<(), StoreError> {
        let conn = self.writer_conn();
        conn.execute("DELETE FROM palette_recents", [])?;
        Ok(())
    }

    /// Returns the SQLite EXPLAIN QUERY PLAN description for a contact prefix lookup (used by tests).
    #[cfg(test)]
    pub(crate) fn explain_contact_prefix_plan(&self, role: ContactRole, prefix: &str) -> String {
        let conn = self.reader_conn();
        let q = prefix.trim().to_ascii_lowercase();
        let upper = prefix_upper_bound(&q).unwrap_or_else(|| "z".to_owned());
        let role_str = role.as_db_filter().unwrap_or("sender");
        let mut stmt = conn
            .prepare(
                "EXPLAIN QUERY PLAN SELECT email, display_name, role, message_count, last_seen_at \
                 FROM contact_index WHERE role = ?1 AND email >= ?2 AND email < ?3 \
                 ORDER BY message_count DESC, last_seen_at DESC LIMIT 10",
            )
            .expect("explain stmt");
        let rows = stmt
            .query_map(params![role_str, q, upper], |r| r.get::<_, String>(3))
            .expect("explain query");
        rows.filter_map(Result::ok).collect::<Vec<_>>().join(" | ")
    }
}

fn query_contact_range(
    conn: &rusqlite::Connection,
    role: ContactRole,
    column: &str,
    lower: &str,
    upper: &str,
    limit: usize,
) -> Result<Vec<ContactSuggestion>, StoreError> {
    let mut out = Vec::new();
    match (role.as_db_filter(), column) {
        (Some(role_str), "email") => {
            let mut stmt = conn.prepare(
                r#"SELECT email, display_name, role, message_count, last_seen_at
                   FROM contact_index
                   WHERE role = ?1 AND email >= ?2 AND email < ?3
                   ORDER BY message_count DESC, last_seen_at DESC
                   LIMIT ?4"#,
            )?;
            let rows = stmt.query_map(
                params![role_str, lower, upper, limit as i64],
                map_contact_row,
            )?;
            for r in rows {
                out.push(r?);
            }
        }
        (Some(role_str), "display_name") => {
            let mut stmt = conn.prepare(
                r#"SELECT email, display_name, role, message_count, last_seen_at
                   FROM contact_index
                   WHERE role = ?1 AND display_name >= ?2 AND display_name < ?3
                   ORDER BY message_count DESC, last_seen_at DESC
                   LIMIT ?4"#,
            )?;
            let rows = stmt.query_map(
                params![role_str, lower, upper, limit as i64],
                map_contact_row,
            )?;
            for r in rows {
                out.push(r?);
            }
        }
        (None, "email") => {
            let mut stmt = conn.prepare(
                r#"SELECT email, display_name, role, message_count, last_seen_at
                   FROM contact_index
                   WHERE email >= ?1 AND email < ?2
                   ORDER BY message_count DESC, last_seen_at DESC
                   LIMIT ?3"#,
            )?;
            let rows = stmt.query_map(params![lower, upper, limit as i64], map_contact_row)?;
            for r in rows {
                out.push(r?);
            }
        }
        (None, _) => {
            let mut stmt = conn.prepare(
                r#"SELECT email, display_name, role, message_count, last_seen_at
                   FROM contact_index
                   WHERE display_name >= ?1 AND display_name < ?2
                   ORDER BY message_count DESC, last_seen_at DESC
                   LIMIT ?3"#,
            )?;
            let rows = stmt.query_map(params![lower, upper, limit as i64], map_contact_row)?;
            for r in rows {
                out.push(r?);
            }
        }
        _ => {}
    }
    Ok(out)
}

/// Computes the exclusive lexicographic upper bound for a `COLLATE NOCASE` prefix range query.
fn prefix_upper_bound(prefix: &str) -> Option<String> {
    let mut chars: Vec<char> = prefix.chars().collect();
    while let Some(last) = chars.pop() {
        let mut next_u32 = (last as u32).saturating_add(1);
        // Skip ASCII uppercase range when incrementing so NOCASE comparison stays tight.
        if (b'A' as u32..=b'Z' as u32).contains(&next_u32) {
            next_u32 = (b'Z' as u32) + 1;
        }
        if let Some(next_ch) = char::from_u32(next_u32) {
            chars.push(next_ch);
            return Some(chars.into_iter().collect());
        }
    }
    None
}

fn like_contains(raw: &str) -> String {
    let escaped = raw
        .trim()
        .to_ascii_lowercase()
        .replace('\\', "\\\\")
        .replace('%', "\\%")
        .replace('_', "\\_");
    format!("%{escaped}%")
}

pub(crate) fn build_fts_query(raw: &str) -> Option<String> {
    let folded = search_key(&[raw]);
    let separated: String = folded
        .chars()
        .map(|c| if c.is_alphanumeric() { c } else { ' ' })
        .collect();
    let tokens: Vec<String> = separated
        .split_whitespace()
        .filter(|tok| !tok.is_empty())
        .map(|tok| format!("\"{}\"*", tok.replace('"', "")))
        .collect();
    if tokens.is_empty() {
        None
    } else {
        Some(tokens.join(" AND "))
    }
}

fn map_contact_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<ContactSuggestion> {
    let role_s: String = r.get(2)?;
    Ok(ContactSuggestion {
        email: r.get(0)?,
        display_name: r.get(1)?,
        role: ContactRole::from_db_str(&role_s),
        message_count: r.get::<_, i64>(3)?.max(0) as u64,
        last_seen_at: r.get(4)?,
    })
}

fn map_recent_search_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<RecentSearch> {
    Ok(RecentSearch {
        query: r.get(0)?,
        used_count: r.get::<_, i64>(1)?.max(0) as u64,
        last_used: r.get(2)?,
    })
}

#[cfg(test)]
#[path = "search_tests.rs"]
mod tests;
