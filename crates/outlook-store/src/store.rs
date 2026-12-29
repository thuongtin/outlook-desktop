use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard};

use outlook_core::secret::sanitize_error_message;
use outlook_core::{
    Account, AccountStateSnapshot, AccountStatus, AppSettings, ParsedImportAccount, ProtocolKind,
    SecretString,
};
use rusqlite::{Connection, OpenFlags, OptionalExtension, params};
use thiserror::Error;

use crate::crypto::{SecretKind, VaultCrypto, VaultError};
use crate::rules::install_junk_rule_triggers;
use crate::schema::{
    configure_connection, harden_db_permissions, prepare_db_permissions,
    rebuild_contact_index_conn, run_migrations,
};

#[derive(Debug, Error)]
pub enum StoreError {
    #[error("sqlite error: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("vault error: {0}")]
    Vault(#[from] VaultError),
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("account not found: {0}")]
    AccountNotFound(i64),
    #[error("account {0} signed out or rotated concurrently during refresh")]
    ConcurrentTokenChange(i64),
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ImportSummary {
    pub total: usize,
    pub imported: usize,
    pub skipped: usize,
    pub replaced: usize,
}

#[derive(Debug, Clone)]
pub struct RotateTokensInput<'a> {
    pub account_id: i64,
    pub email: &'a str,
    pub refresh_token: &'a SecretString,
    pub access_token: &'a SecretString,
    pub access_expires_at: i64,
    pub scope: &'a str,
    pub detected_protocol: Option<ProtocolKind>,
    /// `None` keeps the stored value.
    pub client_id: Option<&'a str>,
    pub now_ms: i64,
}

#[derive(Clone)]
pub struct Store {
    writer: Arc<Mutex<Connection>>,
    reader: Arc<Mutex<Connection>>,
    // A slow FTS scan must not queue foreground reads behind its mutex.
    search_reader: Arc<Mutex<Connection>>,
    crypto: VaultCrypto,
}

impl Store {
    pub fn open(db_path: &Path, crypto: VaultCrypto) -> Result<Self, StoreError> {
        let mut harden_parent = false;
        if let Some(parent) = db_path.parent() {
            if !parent.exists() {
                std::fs::create_dir_all(parent)?;
                harden_parent = true;
            } else if parent.file_name().and_then(|n| n.to_str()) == Some("OutlookDesktop") {
                harden_parent = true;
            }
        }
        prepare_db_permissions(db_path, harden_parent)?;
        let writer = Connection::open(db_path)?;
        configure_connection(&writer, true)?;
        run_migrations(&writer)?;
        install_junk_rule_triggers(&writer)?;
        harden_db_permissions(db_path, harden_parent)?;

        let reader = Connection::open_with_flags(
            db_path,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?;
        configure_connection(&reader, false)?;
        let search_reader = Connection::open_with_flags(
            db_path,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?;
        configure_connection(&search_reader, false)?;

        Ok(Self {
            writer: Arc::new(Mutex::new(writer)),
            reader: Arc::new(Mutex::new(reader)),
            search_reader: Arc::new(Mutex::new(search_reader)),
            crypto,
        })
    }

    pub fn open_in_memory(crypto: VaultCrypto) -> Result<Self, StoreError> {
        let conn = Connection::open_in_memory()?;
        configure_connection(&conn, false)?;
        run_migrations(&conn)?;
        install_junk_rule_triggers(&conn)?;
        let shared = Arc::new(Mutex::new(conn));
        Ok(Self {
            writer: shared.clone(),
            reader: shared.clone(),
            search_reader: shared,
            crypto,
        })
    }

    pub(crate) fn writer_conn(&self) -> MutexGuard<'_, Connection> {
        self.writer.lock().expect("store writer mutex poisoned")
    }

    pub(crate) fn search_conn(&self) -> MutexGuard<'_, Connection> {
        self.search_reader
            .lock()
            .expect("store search mutex poisoned")
    }

    pub(crate) fn reader_conn(&self) -> MutexGuard<'_, Connection> {
        self.reader.lock().expect("store reader mutex poisoned")
    }

    /// Recovers any accounts left in `logging_in` from a previous app crash/exit.
    pub fn recover_interrupted_logins(&self, now_ms: i64) -> Result<usize, StoreError> {
        let conn = self.writer_conn();
        let n = conn.execute(
            r#"UPDATE accounts
               SET auth_state = CASE
                     WHEN refresh_token_enc IS NOT NULL THEN 'ok'
                     ELSE 'not_logged_in'
                   END,
                   updated_at = ?1
               WHERE auth_state = 'logging_in'"#,
            params![now_ms],
        )?;
        Ok(n)
    }

    /// Resets a single stuck `logging_in` account when no live login session exists.
    pub fn cancel_persisted_login(&self, account_id: i64, now_ms: i64) -> Result<bool, StoreError> {
        let conn = self.writer_conn();
        let n = conn.execute(
            r#"UPDATE accounts
               SET auth_state = CASE
                     WHEN refresh_token_enc IS NOT NULL THEN 'ok'
                     ELSE 'not_logged_in'
                   END,
                   updated_at = ?1
               WHERE id = ?2 AND auth_state = 'logging_in'"#,
            params![now_ms, account_id],
        )?;
        Ok(n > 0)
    }

    pub fn vault_label(&self) -> &'static str {
        self.crypto.provider_label()
    }

    pub fn import_accounts(
        &self,
        accounts: &[ParsedImportAccount],
        replace_existing: bool,
        now_ms: i64,
    ) -> Result<ImportSummary, StoreError> {
        let mut conn = self.writer_conn();
        let tx = conn.transaction()?;
        let mut summary = ImportSummary {
            total: accounts.len(),
            ..Default::default()
        };

        for acct in accounts {
            let existing_id: Option<i64> = tx
                .query_row(
                    "SELECT id FROM accounts WHERE email = ?1",
                    params![acct.email],
                    |r| r.get(0),
                )
                .optional()?;

            if let Some(id) = existing_id {
                if !replace_existing {
                    summary.skipped += 1;
                    continue;
                }
                let refresh_enc = acct
                    .refresh_token
                    .as_ref()
                    .map(|s| self.crypto.encrypt(&acct.email, SecretKind::Refresh, s))
                    .transpose()?;
                let password_enc = acct
                    .password
                    .as_ref()
                    .map(|s| self.crypto.encrypt(&acct.email, SecretKind::Password, s))
                    .transpose()?;
                tx.execute(
                    r#"UPDATE accounts
                       SET client_id = CASE WHEN ?2 IS NOT NULL THEN ?1 ELSE client_id END,
                           protocol = CASE WHEN ?2 IS NOT NULL THEN 'auto' ELSE protocol END,
                           granted_scope = CASE WHEN ?2 IS NOT NULL THEN '' ELSE granted_scope END,
                           auth_state = CASE
                               WHEN ?2 IS NOT NULL THEN 'ok'
                               WHEN refresh_token_enc IS NOT NULL THEN auth_state
                               ELSE 'not_logged_in'
                           END,
                           refresh_token_enc = COALESCE(?2, refresh_token_enc),
                           access_token_enc = CASE WHEN ?2 IS NOT NULL THEN NULL ELSE access_token_enc END,
                           access_expires_at = CASE WHEN ?2 IS NOT NULL THEN NULL ELSE access_expires_at END,
                           password_enc = COALESCE(?3, password_enc),
                           last_error_code = CASE WHEN ?2 IS NOT NULL THEN NULL ELSE last_error_code END,
                           last_error_message = CASE WHEN ?2 IS NOT NULL THEN NULL ELSE last_error_message END,
                           last_error_at = CASE WHEN ?2 IS NOT NULL THEN NULL ELSE last_error_at END,
                           consecutive_errors = CASE WHEN ?2 IS NOT NULL THEN 0 ELSE consecutive_errors END,
                           next_retry_at = CASE WHEN ?2 IS NOT NULL THEN NULL ELSE next_retry_at END,
                           updated_at = ?4
                       WHERE id = ?5"#,
                    params![acct.client_id, refresh_enc, password_enc, now_ms, id],
                )?;
                summary.replaced += 1;
            } else {
                let refresh_enc = acct
                    .refresh_token
                    .as_ref()
                    .map(|s| self.crypto.encrypt(&acct.email, SecretKind::Refresh, s))
                    .transpose()?;
                let password_enc = acct
                    .password
                    .as_ref()
                    .map(|s| self.crypto.encrypt(&acct.email, SecretKind::Password, s))
                    .transpose()?;
                let status = if refresh_enc.is_some() {
                    AccountStatus::Ok
                } else {
                    AccountStatus::NotLoggedIn
                };
                tx.execute(
                    r#"INSERT INTO accounts
                       (email, client_id, protocol, auth_state, refresh_token_enc, password_enc, created_at, updated_at)
                       VALUES (?1, ?2, 'auto', ?3, ?4, ?5, ?6, ?6)"#,
                    params![
                        acct.email,
                        acct.client_id,
                        status.as_str(),
                        refresh_enc,
                        password_enc,
                        now_ms
                    ],
                )?;
                summary.imported += 1;
            }
        }

        tx.commit()?;
        Ok(summary)
    }

    pub fn list_accounts(&self) -> Result<Vec<Account>, StoreError> {
        let conn = self.reader_conn();
        let mut stmt = conn.prepare(
            r#"SELECT id, email, client_id, protocol, auth_state,
                      refresh_token_enc IS NOT NULL, password_enc IS NOT NULL,
                      granted_scope, last_error_code, last_error_message, last_error_at,
                      consecutive_errors, next_retry_at, last_checked_at, last_success_at,
                      last_refresh_at, unread_count, total_count, enabled, created_at, updated_at
               FROM accounts
               ORDER BY email ASC"#,
        )?;
        let rows = stmt.query_map([], map_account_row)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    pub fn get_account(&self, id: i64) -> Result<Option<Account>, StoreError> {
        let conn = self.reader_conn();
        conn.query_row(
            r#"SELECT id, email, client_id, protocol, auth_state,
                      refresh_token_enc IS NOT NULL, password_enc IS NOT NULL,
                      granted_scope, last_error_code, last_error_message, last_error_at,
                      consecutive_errors, next_retry_at, last_checked_at, last_success_at,
                      last_refresh_at, unread_count, total_count, enabled, created_at, updated_at
               FROM accounts WHERE id = ?1"#,
            params![id],
            map_account_row,
        )
        .optional()
        .map_err(Into::into)
    }

    pub fn get_account_by_email(&self, email: &str) -> Result<Option<Account>, StoreError> {
        let conn = self.reader_conn();
        conn.query_row(
            r#"SELECT id, email, client_id, protocol, auth_state,
                      refresh_token_enc IS NOT NULL, password_enc IS NOT NULL,
                      granted_scope, last_error_code, last_error_message, last_error_at,
                      consecutive_errors, next_retry_at, last_checked_at, last_success_at,
                      last_refresh_at, unread_count, total_count, enabled, created_at, updated_at
               FROM accounts WHERE email = ?1"#,
            params![email.trim().to_ascii_lowercase()],
            map_account_row,
        )
        .optional()
        .map_err(Into::into)
    }

    pub fn delete_account(&self, id: i64) -> Result<bool, StoreError> {
        let mut conn = self.writer_conn();
        let tx = conn.transaction()?;
        let n = tx.execute("DELETE FROM accounts WHERE id = ?1", params![id])?;
        if n > 0 {
            rebuild_contact_index_conn(&tx)?;
        }
        tx.commit()?;
        Ok(n > 0)
    }

    pub fn set_account_enabled(
        &self,
        id: i64,
        enabled: bool,
        now_ms: i64,
    ) -> Result<(), StoreError> {
        let conn = self.writer_conn();
        conn.execute(
            "UPDATE accounts SET enabled = ?1, updated_at = ?2 WHERE id = ?3",
            params![i32::from(enabled), now_ms, id],
        )?;
        Ok(())
    }

    pub fn get_refresh_token(&self, id: i64) -> Result<Option<SecretString>, StoreError> {
        Ok(self.get_refresh_token_with_ciphertext(id)?.map(|(s, _)| s))
    }

    pub fn get_refresh_token_with_ciphertext(
        &self,
        id: i64,
    ) -> Result<Option<(SecretString, String)>, StoreError> {
        let conn = self.reader_conn();
        let row: Option<(String, Option<String>)> = conn
            .query_row(
                "SELECT email, refresh_token_enc FROM accounts WHERE id = ?1",
                params![id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let Some((email, Some(enc))) = row else {
            return Ok(None);
        };
        let plain = self.crypto.decrypt(&email, SecretKind::Refresh, &enc)?;
        Ok(Some((plain, enc)))
    }

    pub fn get_cached_access_token(
        &self,
        id: i64,
        now_ms: i64,
        margin_ms: i64,
    ) -> Result<Option<(SecretString, String)>, StoreError> {
        let conn = self.reader_conn();
        let row: Option<(String, Option<String>, Option<i64>, String)> = conn
            .query_row(
                "SELECT email, access_token_enc, access_expires_at, granted_scope FROM accounts WHERE id = ?1",
                params![id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .optional()?;
        let Some((email, Some(enc), Some(expires_at), scope)) = row else {
            return Ok(None);
        };
        if expires_at.saturating_sub(margin_ms) <= now_ms {
            return Ok(None);
        }
        let token = self.crypto.decrypt(&email, SecretKind::Access, &enc)?;
        Ok(Some((token, scope)))
    }

    pub fn get_stored_password(&self, id: i64) -> Result<Option<SecretString>, StoreError> {
        let conn = self.reader_conn();
        let row: Option<(String, Option<String>)> = conn
            .query_row(
                "SELECT email, password_enc FROM accounts WHERE id = ?1",
                params![id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let Some((email, Some(enc))) = row else {
            return Ok(None);
        };
        Ok(Some(self.crypto.decrypt(
            &email,
            SecretKind::Password,
            &enc,
        )?))
    }

    pub fn save_rotated_tokens(&self, input: &RotateTokensInput<'_>) -> Result<(), StoreError> {
        self.save_rotated_tokens_inner(input, None)
    }

    /// Persists rotated refresh/access tokens only if `refresh_token_enc` still matches
    /// `expected_refresh_enc`, preventing an in-flight refresh from undoing sign-out or re-import.
    pub fn save_rotated_tokens_if_unchanged(
        &self,
        input: &RotateTokensInput<'_>,
        expected_refresh_enc: &str,
    ) -> Result<(), StoreError> {
        self.save_rotated_tokens_inner(input, Some(expected_refresh_enc))
    }

    fn save_rotated_tokens_inner(
        &self,
        input: &RotateTokensInput<'_>,
        expected_refresh_enc: Option<&str>,
    ) -> Result<(), StoreError> {
        let refresh_enc =
            self.crypto
                .encrypt(input.email, SecretKind::Refresh, input.refresh_token)?;
        let access_enc =
            self.crypto
                .encrypt(input.email, SecretKind::Access, input.access_token)?;
        let conn = self.writer_conn();
        let updated = match (input.detected_protocol, expected_refresh_enc) {
            (Some(proto), Some(expected)) => conn.execute(
                r#"UPDATE accounts
                   SET refresh_token_enc = ?1,
                       access_token_enc = ?2,
                       access_expires_at = ?3,
                       granted_scope = ?4,
                       protocol = ?5,
                       client_id = COALESCE(?9, client_id),
                       auth_state = 'ok',
                       last_error_code = NULL,
                       last_error_message = NULL,
                       last_error_at = NULL,
                       consecutive_errors = 0,
                       next_retry_at = NULL,
                       last_refresh_at = ?6,
                       updated_at = ?6
                   WHERE id = ?7 AND refresh_token_enc = ?8"#,
                params![
                    refresh_enc,
                    access_enc,
                    input.access_expires_at,
                    input.scope,
                    proto.as_str(),
                    input.now_ms,
                    input.account_id,
                    expected,
                    input.client_id
                ],
            )?,
            (None, Some(expected)) => conn.execute(
                r#"UPDATE accounts
                   SET refresh_token_enc = ?1,
                       access_token_enc = ?2,
                       access_expires_at = ?3,
                       granted_scope = ?4,
                       client_id = COALESCE(?8, client_id),
                       auth_state = 'ok',
                       last_error_code = NULL,
                       last_error_message = NULL,
                       last_error_at = NULL,
                       consecutive_errors = 0,
                       next_retry_at = NULL,
                       last_refresh_at = ?5,
                       updated_at = ?5
                   WHERE id = ?6 AND refresh_token_enc = ?7"#,
                params![
                    refresh_enc,
                    access_enc,
                    input.access_expires_at,
                    input.scope,
                    input.now_ms,
                    input.account_id,
                    expected,
                    input.client_id
                ],
            )?,
            (Some(proto), None) => conn.execute(
                r#"UPDATE accounts
                   SET refresh_token_enc = ?1,
                       access_token_enc = ?2,
                       access_expires_at = ?3,
                       granted_scope = ?4,
                       protocol = ?5,
                       client_id = COALESCE(?8, client_id),
                       auth_state = 'ok',
                       last_error_code = NULL,
                       last_error_message = NULL,
                       last_error_at = NULL,
                       consecutive_errors = 0,
                       next_retry_at = NULL,
                       last_refresh_at = ?6,
                       updated_at = ?6
                   WHERE id = ?7"#,
                params![
                    refresh_enc,
                    access_enc,
                    input.access_expires_at,
                    input.scope,
                    proto.as_str(),
                    input.now_ms,
                    input.account_id,
                    input.client_id
                ],
            )?,
            (None, None) => conn.execute(
                r#"UPDATE accounts
                   SET refresh_token_enc = ?1,
                       access_token_enc = ?2,
                       access_expires_at = ?3,
                       granted_scope = ?4,
                       client_id = COALESCE(?7, client_id),
                       auth_state = 'ok',
                       last_error_code = NULL,
                       last_error_message = NULL,
                       last_error_at = NULL,
                       consecutive_errors = 0,
                       next_retry_at = NULL,
                       last_refresh_at = ?5,
                       updated_at = ?5
                   WHERE id = ?6"#,
                params![
                    refresh_enc,
                    access_enc,
                    input.access_expires_at,
                    input.scope,
                    input.now_ms,
                    input.account_id,
                    input.client_id
                ],
            )?,
        };
        if updated == 0 {
            if expected_refresh_enc.is_some() {
                return Err(StoreError::ConcurrentTokenChange(input.account_id));
            }
            return Err(StoreError::AccountNotFound(input.account_id));
        }
        Ok(())
    }

    pub fn clear_account_tokens(&self, id: i64, now_ms: i64) -> Result<(), StoreError> {
        let conn = self.writer_conn();
        conn.execute(
            r#"UPDATE accounts
               SET refresh_token_enc = NULL,
                   access_token_enc = NULL,
                   access_expires_at = NULL,
                   granted_scope = '',
                   auth_state = 'not_logged_in',
                   last_error_code = NULL,
                   last_error_message = NULL,
                   last_error_at = NULL,
                   consecutive_errors = 0,
                   next_retry_at = NULL,
                   updated_at = ?1
               WHERE id = ?2"#,
            params![now_ms, id],
        )?;
        Ok(())
    }

    pub fn update_account_state(
        &self,
        id: i64,
        snapshot: &AccountStateSnapshot,
        now_ms: i64,
    ) -> Result<(), StoreError> {
        let conn = self.writer_conn();
        let err_at = snapshot.last_error_code.as_ref().map(|_| now_ms);
        let clean_msg = snapshot
            .last_error_message
            .as_deref()
            .map(|m| sanitize_error_message(m, 240));
        conn.execute(
            r#"UPDATE accounts
               SET auth_state = ?1,
                   last_error_code = ?2,
                   last_error_message = ?3,
                   last_error_at = COALESCE(?4, last_error_at),
                   consecutive_errors = ?5,
                   next_retry_at = ?6,
                   updated_at = ?7
               WHERE id = ?8"#,
            params![
                snapshot.status.as_str(),
                snapshot.last_error_code,
                clean_msg,
                err_at,
                snapshot.consecutive_errors,
                snapshot.next_retry_at,
                now_ms,
                id
            ],
        )?;
        Ok(())
    }

    pub fn mark_account_checked(&self, id: i64, now_ms: i64, ok: bool) -> Result<(), StoreError> {
        let conn = self.writer_conn();
        if ok {
            // Prefer authoritative server counts synced onto the Inbox folder (or folder totals),
            // falling back to cached messages only when no folder counts are populated yet.
            let folder_counts: Option<(u32, u32)> = conn
                .query_row(
                    r#"SELECT total_count, unread_count
                       FROM folders
                       WHERE account_id = ?1 AND well_known_role = 'inbox'
                       ORDER BY updated_at DESC
                       LIMIT 1"#,
                    params![id],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?;
            let (total_count, unread_count): (u32, u32) = match folder_counts {
                Some((tot, unr)) => (tot, unr),
                None => {
                    let folder_rows: i64 = conn.query_row(
                        "SELECT COUNT(*) FROM folders WHERE account_id = ?1",
                        params![id],
                        |r| r.get(0),
                    )?;
                    if folder_rows > 0 {
                        conn.query_row(
                            "SELECT COALESCE(SUM(total_count), 0), COALESCE(SUM(unread_count), 0) FROM folders WHERE account_id = ?1",
                            params![id],
                            |r| Ok((r.get(0)?, r.get(1)?)),
                        )?
                    } else {
                        conn.query_row(
                            "SELECT COUNT(*), COALESCE(SUM(CASE WHEN is_read = 0 THEN 1 ELSE 0 END), 0) FROM messages WHERE account_id = ?1",
                            params![id],
                            |r| Ok((r.get(0)?, r.get(1)?)),
                        )?
                    }
                }
            };
            conn.execute(
                r#"UPDATE accounts
                   SET auth_state = 'ok',
                       last_checked_at = ?1,
                       last_success_at = ?1,
                       last_error_code = NULL,
                       last_error_message = NULL,
                       consecutive_errors = 0,
                       next_retry_at = NULL,
                       total_count = ?2,
                       unread_count = ?3,
                       updated_at = ?1
                   WHERE id = ?4 AND refresh_token_enc IS NOT NULL"#,
                params![now_ms, total_count, unread_count, id],
            )?;
        } else {
            conn.execute(
                "UPDATE accounts SET last_checked_at = ?1, updated_at = ?1 WHERE id = ?2 AND refresh_token_enc IS NOT NULL",
                params![now_ms, id],
            )?;
        }
        Ok(())
    }

    pub(crate) fn vault(&self) -> &VaultCrypto {
        &self.crypto
    }

    pub fn load_settings(&self) -> Result<AppSettings, StoreError> {
        let conn = self.reader_conn();
        let raw: Option<String> = conn
            .query_row(
                "SELECT value FROM settings WHERE key = 'app_settings'",
                [],
                |r| r.get(0),
            )
            .optional()?;
        match raw {
            Some(json) => Ok(serde_json::from_str::<AppSettings>(&json)
                .unwrap_or_default()
                .clamped()),
            None => Ok(AppSettings::default()),
        }
    }

    pub fn save_settings(&self, settings: &AppSettings) -> Result<(), StoreError> {
        let clamped = settings.clone().clamped();
        let json = serde_json::to_string(&clamped).unwrap_or_else(|_| "{}".into());
        let conn = self.writer_conn();
        conn.execute(
            "INSERT OR REPLACE INTO settings (key, value) VALUES ('app_settings', ?1)",
            params![json],
        )?;
        Ok(())
    }

    /// Exports non-secret account metadata as CSV; never includes tokens or passwords.
    pub fn export_accounts_csv_redacted(&self) -> Result<String, StoreError> {
        let accounts = self.list_accounts()?;
        let mut out = String::from(
            "email,status,protocol,unread_count,total_count,last_checked_at,last_error_code\n",
        );
        for a in accounts {
            let err = a.last_error_code.unwrap_or_default().replace(',', ";");
            out.push_str(&format!(
                "{},{},{},{},{},{},{}\n",
                a.email,
                a.status.as_str(),
                a.protocol.as_str(),
                a.unread_count,
                a.total_count,
                a.last_checked_at.map(|v| v.to_string()).unwrap_or_default(),
                err
            ));
        }
        Ok(out)
    }

    /// Exports redacted diagnostics summary safe for bug reports.
    pub fn export_diagnostics_redacted(&self) -> Result<String, StoreError> {
        let accounts = self.list_accounts()?;
        let settings = self.load_settings()?;
        let mut counts = std::collections::BTreeMap::<&str, usize>::new();
        for a in &accounts {
            *counts.entry(a.status.as_str()).or_insert(0) += 1;
        }
        let payload = serde_json::json!({
            "vault": self.vault_label(),
            "accounts_total": accounts.len(),
            "status_counts": counts,
            "settings": settings,
        });
        Ok(serde_json::to_string_pretty(&payload).unwrap_or_default())
    }
}

fn map_account_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<Account> {
    let proto_s: String = r.get(3)?;
    let state_s: String = r.get(4)?;
    Ok(Account {
        id: r.get(0)?,
        email: r.get(1)?,
        client_id: r.get(2)?,
        protocol: ProtocolKind::from_db_str(&proto_s),
        status: AccountStatus::from_db_str(&state_s),
        has_refresh_token: r.get::<_, i32>(5)? != 0,
        has_stored_password: r.get::<_, i32>(6)? != 0,
        granted_scope: r.get(7)?,
        last_error_code: r.get(8)?,
        last_error_message: r.get(9)?,
        last_error_at: r.get(10)?,
        consecutive_errors: r.get(11)?,
        next_retry_at: r.get(12)?,
        last_checked_at: r.get(13)?,
        last_success_at: r.get(14)?,
        last_refresh_at: r.get(15)?,
        unread_count: r.get(16)?,
        total_count: r.get(17)?,
        enabled: r.get::<_, i32>(18)? != 0,
        created_at: r.get(19)?,
        updated_at: r.get(20)?,
    })
}

#[cfg(test)]
#[path = "store_tests.rs"]
mod tests;
