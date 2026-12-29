use outlook_core::pagination::{next_uid, uid_candidates, window};
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use mail_parser::MessageParser;
use outlook_core::{EmailAddress, SecretString};
use rustls::pki_types::ServerName;
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;
use tokio_rustls::TlsConnector;

use crate::backend::{
    MailBackend, MailError, MessageCursor, MessagePage, RemoteFolder, RemoteMessageMeta,
};

pub const DEFAULT_IMAP_HOST: &str = "outlook.office365.com";
pub const DEFAULT_IMAP_PORT: u16 = 993;
const IMAP_IO_TIMEOUT: Duration = Duration::from_secs(20);

/// Encodes the RFC 7628 / Microsoft Exchange SASL `XOAUTH2` initial client response:
/// `base64("user=<email>\x01auth=Bearer <access_token>\x01\x01")`.
pub fn encode_xoauth2(email: &str, access_token: &SecretString) -> String {
    let raw = format!(
        "user={}\x01auth=Bearer {}\x01\x01",
        email.trim(),
        access_token.expose()
    );
    STANDARD.encode(raw.as_bytes())
}

#[derive(Clone)]
pub struct ImapBackend {
    host: String,
    port: u16,
    tls_config: Arc<rustls::ClientConfig>,
}

impl ImapBackend {
    pub fn production() -> Result<Self, MailError> {
        Self::new(DEFAULT_IMAP_HOST, DEFAULT_IMAP_PORT)
    }

    pub fn new(host: impl Into<String>, port: u16) -> Result<Self, MailError> {
        let mut root_store = rustls::RootCertStore::empty();
        let native = rustls_native_certs::load_native_certs();
        for cert in native.certs {
            let _ = root_store.add(cert);
        }
        let tls_config = rustls::ClientConfig::builder_with_provider(Arc::new(
            rustls::crypto::aws_lc_rs::default_provider(),
        ))
        .with_safe_default_protocol_versions()
        .map_err(|e| MailError::Imap(format!("TLS init failed: {e}")))?
        .with_root_certificates(root_store)
        .with_no_client_auth();
        Ok(Self {
            host: host.into(),
            port,
            tls_config: Arc::new(tls_config),
        })
    }

    async fn connect_and_auth(
        &self,
        email: &str,
        access_token: &SecretString,
    ) -> Result<ImapClient<tokio_rustls::client::TlsStream<TcpStream>>, MailError> {
        let tcp = tokio::time::timeout(
            IMAP_IO_TIMEOUT,
            TcpStream::connect((self.host.as_str(), self.port)),
        )
        .await
        .map_err(|_| MailError::Network("IMAP connect timed out".into()))?
        .map_err(|e| MailError::Network(e.to_string()))?;

        let server_name = ServerName::try_from(self.host.clone())
            .map_err(|e| MailError::Imap(format!("invalid TLS server name: {e}")))?;
        let connector = TlsConnector::from(self.tls_config.clone());
        let tls = tokio::time::timeout(IMAP_IO_TIMEOUT, connector.connect(server_name, tcp))
            .await
            .map_err(|_| MailError::Network("IMAP TLS handshake timed out".into()))?
            .map_err(|e| MailError::Network(e.to_string()))?;

        let mut client = ImapClient::new(tls);
        client.read_greeting().await?;
        client.authenticate_xoauth2(email, access_token).await?;
        Ok(client)
    }
}

#[async_trait]
impl MailBackend for ImapBackend {
    async fn list_folders(
        &self,
        access_token: &SecretString,
        email: &str,
    ) -> Result<Vec<RemoteFolder>, MailError> {
        let mut client = self.connect_and_auth(email, access_token).await?;
        let folders = client.list_folders().await?;
        let _ = client.logout().await;
        Ok(folders)
    }

    async fn fetch_messages(
        &self,
        access_token: &SecretString,
        email: &str,
        folder: &RemoteFolder,
        top: usize,
    ) -> Result<Vec<RemoteMessageMeta>, MailError> {
        Ok(self
            .fetch_message_page(access_token, email, folder, top, None)
            .await?
            .messages)
    }

    async fn fetch_message_page(
        &self,
        access_token: &SecretString,
        email: &str,
        folder: &RemoteFolder,
        top: usize,
        cursor: Option<&MessageCursor>,
    ) -> Result<MessagePage, MailError> {
        let mut client = self.connect_and_auth(email, access_token).await?;
        let msgs = client.fetch_page(&folder.remote_id, top, cursor).await?;
        let _ = client.logout().await;
        Ok(msgs)
    }

    async fn fetch_raw_mime(
        &self,
        access_token: &SecretString,
        email: &str,
        folder_remote_id: &str,
        message_remote_id: &str,
        max_bytes: usize,
    ) -> Result<Vec<u8>, MailError> {
        let (expected_uidvalidity, uid) = parse_imap_remote_id(message_remote_id)
            .ok_or_else(|| MailError::Imap("invalid IMAP remote_id".into()))?;
        let mut client = self.connect_and_auth(email, access_token).await?;
        let raw = client
            .fetch_raw_uid(folder_remote_id, expected_uidvalidity, uid, max_bytes)
            .await?;
        let _ = client.logout().await;
        Ok(raw)
    }

    async fn search_server(
        &self,
        access_token: &SecretString,
        email: &str,
        query: &str,
        top: usize,
    ) -> Result<Vec<RemoteMessageMeta>, MailError> {
        let trimmed = query.trim();
        if trimmed.is_empty() {
            return Ok(Vec::new());
        }
        let mut client = self.connect_and_auth(email, access_token).await?;
        let msgs = client.search_inbox("INBOX", trimmed, top).await?;
        let _ = client.logout().await;
        Ok(msgs)
    }

    async fn whoami_emails(&self, _access_token: &SecretString) -> Result<Vec<String>, MailError> {
        Ok(Vec::new())
    }
}

/// Minimal async IMAP4rev1 session over any byte stream (TLS in production, duplex stream in tests).
pub struct ImapClient<S> {
    reader: BufReader<S>,
    tag_seq: u32,
}

#[derive(Debug)]
struct ImapResponse {
    untagged: Vec<Vec<u8>>,
}

impl<S: AsyncRead + AsyncWrite + Unpin> ImapClient<S> {
    pub fn new(stream: S) -> Self {
        Self {
            reader: BufReader::new(stream),
            tag_seq: 0,
        }
    }

    fn next_tag(&mut self) -> String {
        self.tag_seq += 1;
        format!("A{:04}", self.tag_seq)
    }

    pub async fn read_greeting(&mut self) -> Result<(), MailError> {
        let mut line = String::new();
        tokio::time::timeout(IMAP_IO_TIMEOUT, self.reader.read_line(&mut line))
            .await
            .map_err(|_| MailError::Network("IMAP greeting timed out".into()))?
            .map_err(|e| MailError::Network(e.to_string()))?;
        if !line.starts_with("* OK") && !line.starts_with("* PREAUTH") {
            return Err(MailError::Imap(format!(
                "unexpected greeting: {}",
                line.trim()
            )));
        }
        Ok(())
    }

    pub async fn authenticate_xoauth2(
        &mut self,
        email: &str,
        access_token: &SecretString,
    ) -> Result<(), MailError> {
        let tag = self.next_tag();
        let xoauth = encode_xoauth2(email, access_token);
        let cmd = format!("{tag} AUTHENTICATE XOAUTH2 {xoauth}\r\n");
        self.write_all(cmd.as_bytes()).await?;

        loop {
            let mut line = String::new();
            let n = tokio::time::timeout(IMAP_IO_TIMEOUT, self.reader.read_line(&mut line))
                .await
                .map_err(|_| MailError::Network("IMAP auth timed out".into()))?
                .map_err(|e| MailError::Network(e.to_string()))?;
            if n == 0 {
                return Err(MailError::Imap("EOF during XOAUTH2 auth".into()));
            }
            if line.starts_with("+ ") {
                // Microsoft returns base64 JSON error on SASL challenge; send empty CRLF to finalize.
                self.write_all(b"\r\n").await?;
                continue;
            }
            if line.starts_with(&tag) {
                let rest = line[tag.len()..].trim();
                if rest.starts_with("OK") {
                    return Ok(());
                }
                return Err(MailError::Unauthorized(format!(
                    "IMAP XOAUTH2 failed: {rest}"
                )));
            }
        }
    }

    pub async fn list_folders(&mut self) -> Result<Vec<RemoteFolder>, MailError> {
        let resp = self.command("LIST \"\" \"*\"").await?;
        let mut folders = Vec::new();
        let mut flagged_junk = Vec::new();
        for raw in resp.untagged {
            let line = String::from_utf8_lossy(&raw);
            if let Some(name) = parse_list_mailbox_name(&line) {
                let role = if has_junk_attribute(&line) {
                    flagged_junk.push(name.clone());
                    Some("junk".into())
                } else {
                    infer_imap_role(&name)
                };
                folders.push(RemoteFolder {
                    remote_id: name.clone(),
                    display_name: name,
                    well_known_role: role,
                    unread_count: 0,
                    total_count: 0,
                    imap_uidvalidity: None,
                    imap_last_uid: None,
                });
            }
        }
        // The server's own flag wins over a user folder that is merely named like Junk.
        if !flagged_junk.is_empty() {
            for folder in &mut folders {
                if folder.well_known_role.as_deref() == Some("junk")
                    && !flagged_junk.contains(&folder.remote_id)
                {
                    folder.well_known_role = None;
                }
            }
        }
        if folders.is_empty() {
            folders.push(RemoteFolder {
                remote_id: "INBOX".into(),
                display_name: "Inbox".into(),
                well_known_role: Some("inbox".into()),
                unread_count: 0,
                total_count: 0,
                imap_uidvalidity: None,
                imap_last_uid: None,
            });
        }
        // Query authoritative total/unread counts for Inbox (and Junk) via IMAP STATUS.
        for folder in &mut folders {
            if matches!(folder.well_known_role.as_deref(), Some("inbox" | "junk"))
                && let Ok((messages, unseen)) = self.status_counts(&folder.remote_id).await
            {
                folder.total_count = messages;
                folder.unread_count = unseen;
            }
        }
        Ok(folders)
    }

    async fn status_counts(&mut self, folder: &str) -> Result<(u32, u32), MailError> {
        let escaped = folder.replace('\\', "\\\\").replace('"', "\\\"");
        let resp = self
            .command(&format!("STATUS \"{escaped}\" (MESSAGES UNSEEN)"))
            .await?;
        for raw in resp.untagged {
            let line = String::from_utf8_lossy(&raw);
            if line.contains("STATUS") {
                let messages = extract_u32_after(&line, "MESSAGES ").unwrap_or(0);
                let unseen = extract_u32_after(&line, "UNSEEN ").unwrap_or(0);
                return Ok((messages, unseen));
            }
        }
        Ok((0, 0))
    }

    pub async fn fetch_latest(
        &mut self,
        folder: &str,
        top: usize,
    ) -> Result<Vec<RemoteMessageMeta>, MailError> {
        Ok(self.fetch_page(folder, top, None).await?.messages)
    }

    pub async fn fetch_page(
        &mut self,
        folder: &str,
        top: usize,
        cursor: Option<&MessageCursor>,
    ) -> Result<MessagePage, MailError> {
        let uidvalidity = self.examine_folder(folder).await?;
        if uidvalidity == 0 {
            return Err(MailError::Imap("Missing UIDVALIDITY".into()));
        }
        let (through, command) = match cursor {
            None => (u32::MAX, "UID SEARCH ALL".to_owned()),
            Some(MessageCursor::Imap {
                uidvalidity: expected,
                through,
            }) if *expected == uidvalidity && *through > 0 => {
                (*through, format!("UID SEARCH UID 1:{through}"))
            }
            _ => {
                return Err(MailError::Imap(
                    "UIDVALIDITY or protocol changed. Refresh the folder.".into(),
                ));
            }
        };
        let search = self.command(&command).await?;
        let mut uids = parse_search_uids(&search.untagged)?;
        uids.sort_unstable_by(|a, b| b.cmp(a));
        let candidates = uid_candidates(&uids, through);
        let (count, more) = window(candidates.len(), top);
        let selected = &candidates[..count];
        let next = more.then(|| MessageCursor::Imap {
            uidvalidity,
            through: next_uid(selected[count - 1]),
        });
        let mut messages = Vec::new();
        if !selected.is_empty() {
            let mut wanted: std::collections::HashSet<_> = selected.iter().copied().collect();
            for item in self
                .fetch_uids_metadata(folder, selected, uidvalidity)
                .await?
            {
                if parse_imap_remote_id(&item.remote_id).is_some_and(|(_, uid)| wanted.remove(&uid))
                {
                    messages.push(item);
                }
            }
            if !wanted.is_empty() {
                // A concurrent expunge is harmless. An incomplete FETCH for
                // a still-present UID must not move the cursor past it.
                let missing = wanted
                    .iter()
                    .map(u32::to_string)
                    .collect::<Vec<_>>()
                    .join(",");
                let check = self.command(&format!("UID SEARCH UID {missing}")).await?;
                if parse_search_uids(&check.untagged)?
                    .iter()
                    .any(|uid| wanted.contains(uid))
                {
                    return Err(MailError::Imap(
                        "Incomplete UID FETCH. Retry this page.".into(),
                    ));
                }
            }
        }
        Ok(MessagePage { messages, next })
    }

    pub async fn search_inbox(
        &mut self,
        folder: &str,
        query: &str,
        top: usize,
    ) -> Result<Vec<RemoteMessageMeta>, MailError> {
        let uidvalidity = self.examine_folder(folder).await?;
        let escaped = query.replace('\\', "").replace('"', " ");
        let search = self
            .command(&format!("UID SEARCH CHARSET UTF-8 TEXT \"{escaped}\""))
            .await;
        let search = match search {
            Ok(r) => r,
            Err(_) => {
                self.command(&format!("UID SEARCH TEXT \"{escaped}\""))
                    .await?
            }
        };
        let mut uids = parse_search_uids(&search.untagged)?;
        uids.sort_unstable();
        let selected: Vec<u32> = uids.into_iter().rev().take(top.clamp(1, 50)).collect();
        if selected.is_empty() {
            return Ok(Vec::new());
        }
        self.fetch_uids_metadata(folder, &selected, uidvalidity)
            .await
    }

    pub async fn fetch_raw_uid(
        &mut self,
        folder: &str,
        expected_uidvalidity: Option<u32>,
        uid: u32,
        max_bytes: usize,
    ) -> Result<Vec<u8>, MailError> {
        let actual_uidvalidity = self.examine_folder(folder).await?;
        if let Some(expected) = expected_uidvalidity
            && expected != actual_uidvalidity
        {
            return Err(MailError::Imap(format!(
                "IMAP UIDVALIDITY changed for {folder} (cached {expected}, server {actual_uidvalidity}); re-sync mailbox before opening"
            )));
        }
        let resp = self
            .command_with_limit(&format!("UID FETCH {uid} (BODY.PEEK[])"), max_bytes)
            .await?;
        for item in resp.untagged {
            if let Some(lit) = extract_first_literal(&item) {
                return Ok(lit);
            }
        }
        Err(MailError::Imap("IMAP FETCH returned no RFC822 body".into()))
    }

    pub async fn logout(&mut self) -> Result<(), MailError> {
        let _ = self.command("LOGOUT").await;
        Ok(())
    }

    async fn examine_folder(&mut self, folder: &str) -> Result<u32, MailError> {
        let escaped = folder.replace('\\', "\\\\").replace('"', "\\\"");
        let resp = self.command(&format!("EXAMINE \"{escaped}\"")).await?;
        for raw in resp.untagged {
            let line = String::from_utf8_lossy(&raw);
            if let Some(pos) = line.find("UIDVALIDITY ") {
                let tail = &line[pos + 12..];
                let digits: String = tail.chars().take_while(|c| c.is_ascii_digit()).collect();
                if let Ok(v) = digits.parse::<u32>() {
                    return Ok(v);
                }
            }
        }
        Ok(0)
    }

    async fn fetch_uids_metadata(
        &mut self,
        folder: &str,
        uids: &[u32],
        uidvalidity: u32,
    ) -> Result<Vec<RemoteMessageMeta>, MailError> {
        let uid_set = uids
            .iter()
            .map(u32::to_string)
            .collect::<Vec<_>>()
            .join(",");
        let resp = self
            .command(&format!(
                "UID FETCH {uid_set} (UID FLAGS RFC822.SIZE BODY.PEEK[]<0.8192>)"
            ))
            .await?;
        let mut out = Vec::new();
        for item in resp.untagged {
            if let Some(meta) = parse_fetch_metadata_item(&item, folder, uidvalidity) {
                out.push(meta);
            }
        }
        out.sort_by_key(|a| std::cmp::Reverse(a.received_at));
        Ok(out)
    }

    async fn command(&mut self, cmd: &str) -> Result<ImapResponse, MailError> {
        self.command_with_limit(cmd, 8 * 1024 * 1024).await
    }

    async fn command_with_limit(
        &mut self,
        cmd: &str,
        max_literal_bytes: usize,
    ) -> Result<ImapResponse, MailError> {
        let tag = self.next_tag();
        let line = format!("{tag} {cmd}\r\n");
        self.write_all(line.as_bytes()).await?;

        let mut untagged = Vec::new();
        loop {
            let mut buf = Vec::new();
            let n = tokio::time::timeout(IMAP_IO_TIMEOUT, self.reader.read_until(b'\n', &mut buf))
                .await
                .map_err(|_| MailError::Network("IMAP read timed out".into()))?
                .map_err(|e| MailError::Network(e.to_string()))?;
            if n == 0 {
                return Err(MailError::Imap("unexpected EOF from IMAP server".into()));
            }
            if buf.starts_with(tag.as_bytes()) {
                let tagged = String::from_utf8_lossy(&buf).trim().to_owned();
                let rest = tagged[tag.len()..].trim();
                if rest.starts_with("OK") {
                    return Ok(ImapResponse { untagged });
                }
                return Err(MailError::Imap(format!("command failed: {rest}")));
            }

            // Read any IMAP literal segments (`{size}\r\n<bytes>`) attached to this untagged response.
            let mut item = buf;
            while let Some(lit_len) = trailing_literal_len(&item) {
                if lit_len > max_literal_bytes {
                    return Err(MailError::TooLarge(max_literal_bytes));
                }
                let mut lit = vec![0u8; lit_len];
                tokio::time::timeout(IMAP_IO_TIMEOUT, self.reader.read_exact(&mut lit))
                    .await
                    .map_err(|_| MailError::Network("IMAP literal read timed out".into()))?
                    .map_err(|e| MailError::Network(e.to_string()))?;
                item.extend_from_slice(&lit);

                let mut tail = Vec::new();
                let _ =
                    tokio::time::timeout(IMAP_IO_TIMEOUT, self.reader.read_until(b'\n', &mut tail))
                        .await
                        .map_err(|_| MailError::Network("IMAP tail read timed out".into()))?
                        .map_err(|e| MailError::Network(e.to_string()))?;
                item.extend_from_slice(&tail);
            }
            untagged.push(item);
        }
    }

    async fn write_all(&mut self, data: &[u8]) -> Result<(), MailError> {
        let inner = self.reader.get_mut();
        tokio::time::timeout(IMAP_IO_TIMEOUT, inner.write_all(data))
            .await
            .map_err(|_| MailError::Network("IMAP write timed out".into()))?
            .map_err(|e| MailError::Network(e.to_string()))?;
        tokio::time::timeout(IMAP_IO_TIMEOUT, inner.flush())
            .await
            .map_err(|_| MailError::Network("IMAP flush timed out".into()))?
            .map_err(|e| MailError::Network(e.to_string()))
    }
}

fn trailing_literal_len(line: &[u8]) -> Option<usize> {
    let trimmed = line
        .strip_suffix(b"\r\n")
        .or_else(|| line.strip_suffix(b"\n"))?;
    if !trimmed.ends_with(b"}") {
        return None;
    }
    let open = trimmed.iter().rposition(|&b| b == b'{')?;
    let digits = std::str::from_utf8(&trimmed[open + 1..trimmed.len() - 1]).ok()?;
    let clean = digits.strip_suffix('+').unwrap_or(digits);
    clean.parse::<usize>().ok()
}

fn split_fetch_attrs_and_literals(item: &[u8]) -> (String, Vec<Vec<u8>>) {
    let mut attrs = Vec::new();
    let mut literals = Vec::new();
    let mut pos = 0usize;
    while pos < item.len() {
        let Some(open_rel) = item[pos..].iter().position(|&b| b == b'{') else {
            attrs.extend_from_slice(&item[pos..]);
            break;
        };
        let open = pos + open_rel;
        let Some(close_rel) = item[open + 1..].iter().position(|&b| b == b'}') else {
            attrs.extend_from_slice(&item[pos..]);
            break;
        };
        let close = open + 1 + close_rel;
        let digits = std::str::from_utf8(&item[open + 1..close]).ok();
        let after = item.get(close + 1..close + 3);
        if let (Some(d), Some(b"\r\n")) = (digits, after)
            && let Ok(len) = d.strip_suffix('+').unwrap_or(d).parse::<usize>()
        {
            attrs.extend_from_slice(&item[pos..open]);
            attrs.push(b' ');
            let start = close + 3;
            let end = (start + len).min(item.len());
            literals.push(item[start..end].to_vec());
            pos = end;
            continue;
        }
        attrs.extend_from_slice(&item[pos..=close]);
        pos = close + 1;
    }
    (String::from_utf8_lossy(&attrs).into_owned(), literals)
}

fn extract_first_literal(item: &[u8]) -> Option<Vec<u8>> {
    split_fetch_attrs_and_literals(item).1.into_iter().next()
}

/// Parses a single RFC 3501 quoted string at the start of `input`, unescaping `\"` and `\\`,
/// returning `(unescaped_value, remaining_slice)`.
fn parse_imap_quoted_string(input: &str) -> Option<(String, &str)> {
    let bytes = input.as_bytes();
    if bytes.first() != Some(&b'"') {
        return None;
    }
    let mut out = String::new();
    let mut chars = input[1..].char_indices();
    while let Some((idx, ch)) = chars.next() {
        match ch {
            '\\' => {
                let (_, escaped) = chars.next()?;
                out.push(escaped);
            }
            '"' => {
                let rest = &input[1 + idx + 1..];
                return Some((out, rest));
            }
            other => out.push(other),
        }
    }
    None
}

fn parse_list_mailbox_name(line: &str) -> Option<String> {
    let trimmed = line.trim();
    if !trimmed.starts_with("* LIST ") {
        return None;
    }
    let close_paren = trimmed.find(')')?;
    let rest = trimmed[close_paren + 1..].trim();
    // Format: `<delim> <mailbox>` where `<delim>` is a quoted string (e.g. `"/"` or `"\\"`) or `NIL`.
    let after_delim = if rest.starts_with('"') {
        let (_, rem) = parse_imap_quoted_string(rest)?;
        rem.trim()
    } else {
        rest.split_once(' ')?.1.trim()
    };
    let name = if after_delim.starts_with('"') {
        let (unescaped, _) = parse_imap_quoted_string(after_delim)?;
        unescaped
    } else {
        after_delim.trim().to_owned()
    };
    if name.is_empty() { None } else { Some(name) }
}

/// RFC 6154 special-use flag, which also identifies a localized Junk folder.
fn has_junk_attribute(list_line: &str) -> bool {
    list_line
        .split_once('(')
        .and_then(|(_, rest)| rest.split_once(')'))
        .is_some_and(|(flags, _)| {
            flags
                .split_whitespace()
                .any(|flag| flag.eq_ignore_ascii_case("\\Junk"))
        })
}

fn infer_imap_role(name: &str) -> Option<String> {
    match name.trim().to_ascii_lowercase().as_str() {
        "inbox" => Some("inbox".into()),
        "junk" | "junk email" | "spam" => Some("junk".into()),
        "sent" | "sent items" => Some("sent".into()),
        "drafts" => Some("drafts".into()),
        "archive" => Some("archive".into()),
        "deleted" | "deleted items" | "trash" => Some("deleted".into()),
        _ => None,
    }
}

fn parse_search_uids(untagged: &[Vec<u8>]) -> Result<Vec<u32>, MailError> {
    let mut uids = Vec::new();
    let mut found = false;
    for raw in untagged {
        let line = String::from_utf8_lossy(raw);
        let mut parts = line.split_whitespace();
        if parts.next() != Some("*")
            || !parts
                .next()
                .is_some_and(|s| s.eq_ignore_ascii_case("SEARCH"))
        {
            continue;
        }
        found = true;
        for tok in parts {
            let uid = tok
                .parse::<u32>()
                .ok()
                .filter(|n| *n != 0)
                .ok_or_else(|| MailError::Imap("Invalid UID in SEARCH response".into()))?;
            uids.push(uid);
        }
    }
    if !found {
        return Err(MailError::Imap("Missing SEARCH response".into()));
    }
    Ok(uids)
}

pub(crate) fn parse_imap_remote_id(remote_id: &str) -> Option<(Option<u32>, u32)> {
    // Supports `{folder}:{uidvalidity}:{uid}` (current) as well as legacy `{uidvalidity}:{uid}` or `{uid}`.
    let mut rev = remote_id.rsplit(':');
    let uid = rev.next()?.parse::<u32>().ok()?;
    let uv = match rev.next() {
        Some(uv_str) => Some(uv_str.parse::<u32>().ok()?),
        None => None,
    };
    Some((uv, uid))
}

fn parse_fetch_metadata_item(
    item: &[u8],
    folder: &str,
    uidvalidity: u32,
) -> Option<RemoteMessageMeta> {
    let (attrs, literals) = split_fetch_attrs_and_literals(item);
    if !attrs.contains("FETCH") {
        return None;
    }
    let uid = extract_u32_after(&attrs, "UID ")?;
    let size_bytes = extract_u32_after(&attrs, "RFC822.SIZE ").unwrap_or(0) as usize;
    let is_read = attrs.contains("\\Seen");

    let primary_bytes = literals.first().map(Vec::as_slice).unwrap_or(&[]);
    let fallback_text_bytes = literals.get(1).map(Vec::as_slice).unwrap_or(&[]);

    let parsed = MessageParser::default().parse(primary_bytes);
    let (
        subject,
        sender_name,
        sender_email,
        to_recipients,
        cc_recipients,
        internet_message_id,
        received_at,
        decoded_preview,
        detected_attachments,
    ) = if let Some(msg) = parsed {
        let from_first = msg.from().and_then(|a| a.first());
        let sender_name = from_first.and_then(|a| a.name()).unwrap_or("").to_owned();
        let sender_email = from_first
            .and_then(|a| a.address())
            .unwrap_or("")
            .to_ascii_lowercase();
        let to = msg
            .to()
            .map(|a| {
                a.mailboxes()
                    .filter_map(|addr| {
                        Some(EmailAddress {
                            name: addr.name().unwrap_or("").to_owned(),
                            address: addr.address()?.to_ascii_lowercase(),
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();
        let cc = msg
            .cc()
            .map(|a| {
                a.mailboxes()
                    .filter_map(|addr| {
                        Some(EmailAddress {
                            name: addr.name().unwrap_or("").to_owned(),
                            address: addr.address()?.to_ascii_lowercase(),
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();
        let ts = msg.date().map(|d| d.to_timestamp() * 1000).unwrap_or(0);
        // Decode MIME transfer encodings (base64 / quoted-printable / multipart) before previewing.
        let decoded_body = msg
            .body_text(0)
            .map(|s| s.into_owned())
            .or_else(|| msg.body_html(0).map(|h| strip_html_for_preview(&h)))
            .unwrap_or_default();
        let has_att = msg.attachments().next().is_some()
            || String::from_utf8_lossy(&primary_bytes[..primary_bytes.len().min(2048)])
                .to_ascii_lowercase()
                .contains("multipart/mixed");
        (
            msg.subject().unwrap_or("").to_owned(),
            sender_name,
            sender_email,
            to,
            cc,
            msg.message_id().unwrap_or("").to_owned(),
            ts,
            decoded_body,
            has_att,
        )
    } else {
        (
            String::new(),
            String::new(),
            String::new(),
            vec![],
            vec![],
            String::new(),
            0,
            String::new(),
            false,
        )
    };

    let raw_preview = if !decoded_preview.trim().is_empty() {
        decoded_preview
    } else {
        String::from_utf8_lossy(fallback_text_bytes).into_owned()
    };

    let snippet: String = raw_preview
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(500)
        .collect();

    Some(RemoteMessageMeta {
        remote_id: format!("{folder}:{uidvalidity}:{uid}"),
        parent_folder_remote_id: Some(folder.to_owned()),
        internet_message_id,
        received_at,
        subject,
        sender_name,
        sender_email,
        to_recipients,
        cc_recipients,
        snippet,
        is_read,
        has_attachments: detected_attachments,
        size_bytes,
    })
}

fn strip_html_for_preview(html: &str) -> String {
    let mut out = String::with_capacity(html.len().min(1024));
    let mut in_tag = false;
    for ch in html.chars() {
        match ch {
            '<' => in_tag = true,
            '>' => {
                in_tag = false;
                out.push(' ');
            }
            _ if !in_tag => out.push(ch),
            _ => {}
        }
    }
    out
}

fn extract_u32_after(haystack: &str, needle: &str) -> Option<u32> {
    let idx = haystack.find(needle)?;
    let tail = &haystack[idx + needle.len()..];
    let digits: String = tail.chars().take_while(|c| c.is_ascii_digit()).collect();
    digits.parse::<u32>().ok()
}

#[cfg(test)]
#[path = "imap_tests.rs"]
mod tests;
