# Outlook Desktop (GPUI + gpui-kit) Design Document

Date: 2026-12-21
Status: Implemented. This document covers the design up to v0.2.x; for replies, alert rules, Telegram and MCP added in v0.3.0, and for the redesigned interface in v0.4.0, see the README.
Target Platform: macOS (Apple Silicon arm64, native desktop binary)
Location: Standalone Cargo workspace

---

## 1. Goals, Scope, and Repository Placement

### 1.1 Goals
Build a native, fast macOS desktop email client for managing and monitoring many Outlook / Hotmail / Microsoft 365 mailboxes using Mozilla Thunderbird's public OAuth2 client (`9e5f94bc-e8a4-4e73-b8be-63364c29d753`) and Rust's GPUI + `gpui-kit` UI framework.

Core capabilities:
1. Check email across one, selected, or all Outlook accounts (manual and periodic).
2. Fast local full-text search (SQLite FTS5) over synced headers/bodies plus on-demand server search (Microsoft Graph `$search` and IMAP `SEARCH`).
3. Bulk and single import of accounts **with** refresh tokens (`outlook.txt` and variants) and **without** tokens (interactive sign-in via system browser PKCE or device code).
4. Explicit per-account login and health state machine with clear status badges and actionable recovery.
5. Configurable periodic checking with jitter, per-account backoff, and a global `max_concurrent_threads` concurrency cap.
6. Strict credential security: macOS Keychain-backed encryption at rest, zero secret logging, and automatic redaction in UI copy/export.
7. OTP / verification code detection (ported from the Cloudflare Worker's multilingual detector) with one-click copy in the mailbox view.

8. Native OS notifications for newly synced inbox mail while the app is running, including minimized windows.

### 1.2 Non-Goals (v1)
- Sending/composing emails or calendar/contacts sync (read-only inbox/folder monitoring and inspection first; compose can be added later because Thunderbird scopes already cover read/write).
- Modifying or breaking the existing TypeScript Cloudflare Email Worker (upstream worker repository).

### 1.3 Repository Placement: `desktop/` Cargo Workspace
Standalone Rust Cargo workspace layout:
- **Shared domain contract**: `outlook.txt` parsing rules, Thunderbird token refresh behavior (notably the no-`scope` refresh rule), and multilingual OTP heuristics live beside the Worker that established them.
- **Zero toolchain coupling**: `desktop/Cargo.toml` is a standalone Cargo workspace with its own `desktop/.gitignore` (`target/`). `npm test` / `wrangler` never touch `desktop/`, and `cargo test` never touches TypeScript files.
- **Self-contained workspace**: Design docs, Rust crates, packaging scripts, and README live together.

---

## 2. Upstream Research & Spike Verification

### 2.1 Mozilla Thunderbird OAuth2 Client Parameters (Primary Sources)
Verified directly from Mozilla Thunderbird `comm-central` source (`mailnews/base/src/OAuth2Providers.sys.mjs` and `mailnews/base/src/OAuth2.sys.mjs`) and Microsoft Entra ID v2.0 documentation:

| Parameter | Value | Source |
|---|---|---|
| Client ID (Public Native App) | `9e5f94bc-e8a4-4e73-b8be-63364c29d753` | `OAuth2Providers.sys.mjs` (`login.microsoftonline.com`) & Worker `src/outlook-api.ts` |
| Authorization Endpoint | `https://login.microsoftonline.com/common/oauth2/v2.0/authorize` | `OAuth2Providers.sys.mjs` & Microsoft Entra ID v2.0 |
| Token Endpoint | `https://login.microsoftonline.com/common/oauth2/v2.0/token` | `OAuth2Providers.sys.mjs` & Worker `src/outlook-api.ts` |
| Device Code Endpoint | `https://login.microsoftonline.com/common/oauth2/v2.0/devicecode` | Microsoft Entra ID v2.0 (live-verified accepted for Thunderbird client ID on 2026-12-21) |
| Redirect URI (Interactive) | `http://127.0.0.1:<ephemeral_port>` or `http://localhost:<ephemeral_port>` | `OAuth2.sys.mjs` (`ExternalRequest`, RFC 8252 Section 7.3); both live-verified accepted on Microsoft `/consumers` and `/common` (invalid URI rejected) |
| PKCE | `code_challenge_method=S256` (RFC 7636) | Supported by Entra ID v2.0 public clients; live-verified accepted on `/consumers` and `/common` |
| IMAP Host | `outlook.office365.com:993` (TLS, SASL `XOAUTH2`) | `OAuth2Providers.sys.mjs` & Microsoft Exchange Online IMAP docs |
| Graph API Base | `https://graph.microsoft.com/v1.0` | Worker `src/outlook-api.ts` & Microsoft Graph Mail API docs |

**Scopes defined by Thunderbird `OAuth2Providers.sys.mjs`**:
- **Graph profile (`GRAPH_SCOPES`)**:
  `https://graph.microsoft.com/User.Read https://graph.microsoft.com/MailboxFolder.ReadWrite https://graph.microsoft.com/Mail.ReadWrite https://graph.microsoft.com/Mail.Send offline_access`
- **IMAP profile (`MICROSOFT_SCOPES`)**:
  `https://outlook.office.com/IMAP.AccessAsUser.All https://outlook.office.com/POP.AccessAsUser.All https://outlook.office.com/SMTP.Send offline_access`

**Critical Worker Findings Preserved in Desktop**:
1. **Never send `scope` on `grant_type=refresh_token`** when refreshing an existing token (learned from `docs/outlook-telegram-bot.md` Section 5 and `src/outlook-api.ts`): sending a narrower or mismatched scope like `User.Read Mail.Read offline_access` caused `invalid_grant` / `AADSTS70000` across all 10 live Hotmail/Outlook accounts. Omitting `scope` preserves the exact grant bound to the refresh token.
2. **Rotating refresh tokens**: Microsoft normally returns a new `refresh_token` on every refresh and may invalidate the previous one. Every refresh must run under a per-account lock and atomically persist the new encrypted `(refresh_token, access_token, expires_at, scope)` tuple before releasing the lock.
3. **Protocol auto-detection from token scope**: Microsoft Entra ID v2.0 issues access tokens for one resource per token (`graph.microsoft.com` OR `outlook.office.com`). After refreshing an imported token (without `scope`), we read the JWT `aud` claim if the token has one, otherwise the returned `scope` string:
   - Only Graph permissions (`Mail.Read`, `MailboxFolder.*`, `graph.microsoft.com`) -> route account to **Microsoft Graph** backend.
   - Only Exchange permissions (`IMAP.AccessAsUser.All`, `outlook.office.com`) -> route account to **IMAP XOAUTH2** backend.
   - Both or neither -> keep the requested protocol (**Graph** for Auto).
   - Interactive sign-in never switches protocol from the returned scope: it verifies and stores the protocol whose scopes it requested (**Graph** by default, **IMAP XOAUTH2** only if chosen in Settings).

Sources:
- Mozilla Thunderbird `comm-central`: `https://hg.mozilla.org/comm-central/raw-file/tip/mailnews/base/src/OAuth2Providers.sys.mjs`
- Mozilla Thunderbird `comm-central`: `https://hg.mozilla.org/comm-central/raw-file/tip/mailnews/base/src/OAuth2.sys.mjs`
- Microsoft Entra ID v2.0 Auth Code Flow & PKCE: `https://learn.microsoft.com/en-us/entra/identity-platform/v2-oauth2-auth-code-flow`
- Microsoft Entra ID Device Authorization Grant: `https://learn.microsoft.com/en-us/entra/identity-platform/v2-oauth2-device-code`
- Microsoft Exchange Online IMAP/POP/SMTP OAuth2: `https://learn.microsoft.com/en-us/exchange/client-developer/legacy-protocols/how-to-authenticate-an-imap-pop-smtp-application-by-using-oauth`
- RFC 8252 (OAuth 2.0 for Native Apps, Section 7.3 Loopback Interface Redirection): `https://datatracker.ietf.org/doc/html/rfc8252#section-7.3`

### 2.2 GPUI + `gpui-kit` Version & Build Spike (Verified on macOS arm64 M5)
- **Crate version**: `gpui-kit = "1.1.0"` (single facade dependency from `longbridge/gpui-kit`).
- **Pinned GPUI family**: `gpui = "=0.3.0"`, `gpui_platform = "=0.3.0"`, `gpui_platform_macos = "=0.3.0"`, `gpui-base = "1.1.0"`, `gpui-component = "1.1.0"`, `gpui-kit-assets = "1.1.0"`.
- **Rust edition / toolchain**: Rust `1.100.0` (edition `2024`), macOS `27.2.1` (`arm64`).
- **Spike result**: Built a standalone spike binary importing `gpui_kit::*` plus `TabBar`/`Tab`, `Input`/`InputState`, `Badge`, `Table`, `Button`, `Dialog`, `Notification`, and `gpui_kit::assets::Assets` with `CARGO_BUILD_JOBS=4 nice -n 15 cargo build`. Clean compile succeeded in 1m 11s (1.30s incremental), producing a valid arm64 binary.
- **Key `gpui-kit 1.1.0` components mapped to app screens**:
  - Layout & chrome: `title_bar::TitleBar`, `native_menu`, `sidebar::Sidebar`, `resizable::h_resizable`, `status_bar`, `tab::{TabBar, Tab}`
  - Data display: `table::{DataTable, TableState, TableDelegate}` (virtualized accounts table), `list::{List, ListState, ListDelegate}` (virtualized message list), `badge::Badge`, `tag::Tag`, `text::TextView` (safe rich HTML/plain rendering), `empty::Empty`
  - Inputs & overlays: `input::{Input, InputState}`, `dialog::Dialog`, `sheet::Sheet`, `select::Select`, `switch::Switch`, `slider::Slider`, `checkbox::Checkbox`, `notification::Notification` (toasts via `Root`), `tooltip::Tooltip`, `clipboard::Clipboard`

---

## 3. Architecture & Crate Layout

```text
desktop/
  Cargo.toml                  # Workspace manifest (resolver = "2", edition = "2024")
  .gitignore                  # /target
  crates/
    outlook-core/             # Pure models, import parser, state machine, OTP detector, redaction
    outlook-store/            # rusqlite (bundled SQLite + FTS5) + migrations + Keychain-backed AES-256-GCM vault
    outlook-auth/             # Thunderbird OAuth2: refresh, loopback PKCE, device code, error mapping
    outlook-mail/             # MailBackend trait, GraphBackend, ImapBackend, MIME parse + HTML sanitize
    outlook-scheduler/        # Global concurrency semaphore, priority queue, per-account lock & backoff
    outlook-app/              # GPUI + gpui-kit desktop binary, macOS bundle/signing scripts
```

### 3.1 Runtime Architecture Diagram

```mermaid
flowchart LR
  UI["outlook-app (GPUI + gpui-kit)"]
  SCH["outlook-scheduler (Semaphore + Backoff)"]
  AUTH["outlook-auth (PKCE / Device / Refresh)"]
  MAIL["outlook-mail (Graph + IMAP XOAUTH2)"]
  STORE["outlook-store (SQLite + FTS5 + AES-GCM)"]
  KC["macOS Keychain (Master DEK)"]

  UI -->|"commands (check, import, login, search)"| SCH
  UI -->|"queries (accounts, messages, FTS5)"| STORE
  UI -->|"interactive login"| AUTH
  SCH -->|"bounded permits (max_threads)"| AUTH
  SCH -->|"bounded permits (max_threads)"| MAIL
  AUTH -->|"atomic rotated token save"| STORE
  MAIL -->|"upsert metadata & MIME body"| STORE
  STORE <-->|"load/store 32-byte DEK"| KC
  SCH -->|"events (progress, status, new mail)"| UI
```

### 3.2 Threading & Runtime Boundary
- **UI thread**: GPUI main thread runs rendering and input handling only; zero blocking I/O or network calls on the UI thread.
- **Background async runtime**: A dedicated multi-threaded `tokio` runtime owns `outlook-scheduler`, `outlook-auth`, `outlook-mail`, and `rusqlite` worker pool (`spawn_blocking` on a single writer / WAL reader pool to prevent SQLite `SQLITE_BUSY`).
- **Bridge**: UI dispatches typed `AppCommand` messages over an unbounded `mpsc` channel and subscribes to `AppEvent` snapshots/deltas pumped into GPUI via `cx.spawn` + `AsyncApp::update`.
- **File size discipline**: Every Rust source file kept well under 1,000 lines (target 150 to 450 lines per module).

### 3.3 Key Workspace Dependencies

| Layer | Crate | Features / Notes |
|---|---|---|
| UI | `gpui-kit = "1.1.0"` | Pins `gpui = "=0.3.0"`, `gpui-component = "1.1.0"`, `gpui-kit-assets = "1.1.0"` |
| Storage | `rusqlite` (`https://github.com/rusqlite/rusqlite`) | `features = ["bundled"]` (embeds SQLite with FTS5 compiled in; does not rely on macOS system SQLite; no `sqlx` or `diesel`) |
| Async Runtime | `tokio` | `rt-multi-thread`, `sync`, `time`, `net`, `macros` |
| HTTP / Graph / OAuth | `reqwest` | `rustls-tls-native-roots`, `json`, `stream`, `http2` |
| IMAP XOAUTH2 | `async-imap` + `tokio-rustls` + `rustls-native-certs` | TLS on `outlook.office365.com:993`, SASL `XOAUTH2` |
| MIME & HTML Safety | `mail-parser`, `ammonia` | Pure-Rust RFC 822 parsing and strict HTML allowlist sanitization |
| Crypto & Keychain | `aes-gcm`, `getrandom`, `base64`, `zeroize`, `security-framework` | AES-256-GCM token encryption + macOS Keychain master DEK |
| Testing | `proptest`, `wiremock`, `tempfile` | Property/permutation tests and mock OAuth/Graph HTTP servers |

---

## 4. Data Model & SQLite Storage (`outlook-store`)

- **Driver**: `rusqlite` (`https://github.com/rusqlite/rusqlite`) with `features = ["bundled"]` (sole SQLite library in the workspace; embeds SQLite with `FTS5` enabled so search works identically across macOS versions without depending on system `libsqlite3`).
- **Database file**: `~/Library/Application Support/OutlookDesktop/mailbox.db` (mode `0600`, directory `0700`, `PRAGMA journal_mode = WAL`, `PRAGMA foreign_keys = ON`, `PRAGMA busy_timeout = 5000`, `PRAGMA synchronous = NORMAL`).
- **Concurrency model**: Dedicated single-writer connection guarded by a `Mutex` inside `tokio::task::spawn_blocking` (or dedicated writer thread) plus read-only WAL connections for low-latency UI/FTS5 queries.

### 4.1 Core Tables

```sql
CREATE TABLE accounts (
  id                  INTEGER PRIMARY KEY AUTOINCREMENT,
  email               TEXT NOT NULL UNIQUE COLLATE NOCASE,
  client_id           TEXT NOT NULL DEFAULT '9e5f94bc-e8a4-4e73-b8be-63364c29d753',
  protocol            TEXT NOT NULL DEFAULT 'auto', -- auto | graph | imap
  auth_state          TEXT NOT NULL DEFAULT 'not_logged_in',
                      -- not_logged_in | logging_in | ok | token_expired | locked_needs_verification | rate_limited | error
  refresh_token_enc   TEXT,          -- AES-256-GCM envelope v1.<iv>.<ct>, NULL when not logged in
  access_token_enc    TEXT,          -- AES-256-GCM envelope
  access_expires_at   INTEGER,       -- Unix epoch ms
  password_enc        TEXT,          -- Optional opt-in encrypted password (NULL by default)
  granted_scope       TEXT NOT NULL DEFAULT '',
  last_error_code     TEXT,          -- Non-secret code (e.g. invalid_grant, AADSTS50053, graph_429)
  last_error_message  TEXT,          -- Sanitized short message (<= 240 chars, never contains tokens)
  last_error_at       INTEGER,
  consecutive_errors  INTEGER NOT NULL DEFAULT 0,
  next_retry_at       INTEGER,       -- Backoff / Retry-After deadline (epoch ms)
  last_checked_at     INTEGER,
  last_success_at     INTEGER,
  last_refresh_at     INTEGER,
  unread_count        INTEGER NOT NULL DEFAULT 0,
  total_count         INTEGER NOT NULL DEFAULT 0,
  enabled             INTEGER NOT NULL DEFAULT 1,
  created_at          INTEGER NOT NULL,
  updated_at          INTEGER NOT NULL
);

CREATE TABLE folders (
  id                  INTEGER PRIMARY KEY AUTOINCREMENT,
  account_id          INTEGER NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
  remote_id           TEXT NOT NULL,  -- Graph folder id or IMAP mailbox name (e.g. INBOX)
  display_name        TEXT NOT NULL,
  well_known_role     TEXT,           -- inbox | junk | sent | archive | drafts | deleted | custom
  unread_count        INTEGER NOT NULL DEFAULT 0,
  total_count         INTEGER NOT NULL DEFAULT 0,
  imap_uidvalidity    INTEGER,
  imap_last_uid       INTEGER,
  delta_link          TEXT,           -- Optional Graph delta token
  updated_at          INTEGER NOT NULL,
  UNIQUE (account_id, remote_id)
);

CREATE TABLE messages (
  id                  INTEGER PRIMARY KEY AUTOINCREMENT,
  account_id          INTEGER NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
  folder_id           INTEGER NOT NULL REFERENCES folders(id) ON DELETE CASCADE,
  remote_id           TEXT NOT NULL,  -- Graph message id or IMAP "uidvalidity:uid"
  internet_message_id TEXT NOT NULL DEFAULT '',
  received_at         INTEGER NOT NULL,
  first_seen_at       INTEGER NOT NULL,
  subject             TEXT NOT NULL DEFAULT '',
  sender_name         TEXT NOT NULL DEFAULT '',
  sender_email        TEXT NOT NULL DEFAULT '',
  to_recipients_json  TEXT NOT NULL DEFAULT '[]',
  cc_recipients_json  TEXT NOT NULL DEFAULT '[]',
  snippet             TEXT NOT NULL DEFAULT '',
  body_text           TEXT,           -- Populated lazily when opened (or during body prefetch)
  body_html_sanitized TEXT,           -- Sanitized HTML (no scripts/forms/unsafe URIs)
  raw_mime_sha256     TEXT,
  size_bytes          INTEGER NOT NULL DEFAULT 0,
  otp_code            TEXT,
  priority            TEXT NOT NULL DEFAULT 'normal', -- high | normal
  is_read             INTEGER NOT NULL DEFAULT 0,
  has_attachments     INTEGER NOT NULL DEFAULT 0,
  attachments_json    TEXT NOT NULL DEFAULT '[]',
  folded_search_text  TEXT NOT NULL DEFAULT '',       -- Diacritic-folded text (matches Worker fold())
  UNIQUE (account_id, remote_id)
);

CREATE INDEX idx_messages_account_received ON messages (account_id, received_at DESC, id DESC);
CREATE INDEX idx_messages_folder_received  ON messages (folder_id, received_at DESC, id DESC);
CREATE INDEX idx_messages_received         ON messages (received_at DESC, id DESC);
CREATE INDEX idx_messages_otp              ON messages (otp_code) WHERE otp_code IS NOT NULL;

CREATE VIRTUAL TABLE messages_fts USING fts5(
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

CREATE TABLE settings (
  key   TEXT PRIMARY KEY,
  value TEXT NOT NULL
);
```

Triggers keep `messages_fts` synchronized on `INSERT`, `UPDATE`, and `DELETE` of `messages`.

---

## 5. Account Import Formats (`outlook-core::import`)

Import accepts either a UTF-8 text file (`.txt`) or pasted text in the Import Dialog, plus an optional `--tokens-dir` folder override matching `scripts/import-outlook-accounts.mjs`.

### 5.1 Supported Line Formats
Blank lines, UTF-8 BOM, and lines starting with `#` are ignored. Leading/trailing whitespace on each field is trimmed; emails are normalized to lowercase.

| Category | Format | Fields | Resulting Initial State |
|---|---|---|---|
| With token (Worker standard) | `email\|password\|refresh_token\|client_id\|alias` | 5 | `Ok` (pending first check) |
| With token (4-field) | `email\|password\|refresh_token\|client_id` | 4 | `Ok` (pending first check) |
| With token (3-field A) | `email\|password\|refresh_token` | 3 (col 3 matches `^M\.C`) | `Ok`, default Thunderbird `client_id` |
| With token (3-field B) | `email\|refresh_token\|client_id` | 3 (col 2 matches `^M\.C`) | `Ok` |
| With token (2-field) | `email\|refresh_token` | 2 (col 2 matches `^M\.C`) | `Ok`, default Thunderbird `client_id` |
| Without token (email only) | `email` | 1 | `NotLoggedIn` |
| Without token (email + pass) | `email\|password` or `email:password` | 2 (col 2 does not match `^M\.C`) | `NotLoggedIn` |
| Rotated token JSON dir | `<dir>/<email>.json` (`refresh_token` field) | Override | Replaces col 3 before import |

### 5.2 Validation & Duplicate Rules
- **Email validation**: RFC-compatible mailbox regex, max 320 chars.
- **Refresh token validation**: must start with `M.C`, length 41 to 4091 chars, no whitespace or `|`.
- **Client ID validation**: default allowlist is Thunderbird's public client ID `9e5f94bc-e8a4-4e73-b8be-63364c29d753` (advanced setting can allow custom UUID client IDs if ever needed, clearly flagged in preview).
- **Duplicate emails within the same import batch**: flagged as warning/error in preview (first wins or rejected cleanly; never silently overwrites).
- **Existing accounts in SQLite**:
  - **Default: Skip existing** (prevents stale `outlook.txt` files from overwriting rotated refresh tokens).
  - **Explicit opt-in: Replace token for existing accounts** (clears cached access token, resets backoff and error fields, keeps message history).
- **Passwords & aliases**: discarded immediately by default (matching the Worker). Optional opt-in toggle in Import Dialog ("Store passwords encrypted for manual login copy helper") is OFF by default.
- **Zero-secret error reporting**: parse errors report only `{ line_number, reason }` and never echo raw line contents, passwords, or tokens.

---

## 6. Login State Machine & Authentication (`outlook-auth`)

### 6.1 States

| State | Meaning | Background Periodic Check | Primary User Action |
|---|---|---|---|
| `NotLoggedIn` | Imported without a token or signed out | Paused | Sign in (Browser / Device Code) |
| `LoggingIn` | Interactive PKCE or Device Code flow active | Paused | Cancel / Copy Device Code |
| `Ok` | Valid token; last refresh/check succeeded | Active | Check Now / Open Mailbox |
| `TokenExpired` | Refresh rejected (`invalid_grant`, `interaction_required`, `consent_required`, `login_required`, `access_denied`, `AADSTS70008*`, `AADSTS50173`) | Paused | Re-authenticate / Import Fresh Token |
| `LockedNeedsVerification` | Account locked, disabled, MFA/verification challenge, or conditional access (`AADSTS50053`, `AADSTS50057`, `AADSTS50076`, `AADSTS50079`, `AADSTS53003`, abuse lock) | Paused | Verify in Browser / Re-authenticate |
| `RateLimited` | Microsoft throttling (HTTP 429, `ApplicationThrottled`, `MailboxConcurrency`, `TooManyRequests`) | Auto-resumes after `next_retry_at` | Wait / Check Now (manual override) |
| `Error` | Transient network/TLS/DNS/timeout/5xx/IMAP disconnect | Auto-retries with exponential backoff | Retry Now / Inspect Error |

### 6.2 State Transitions

```mermaid
stateDiagram-v2
  [*] --> NotLoggedIn : import without token
  [*] --> Ok : import with token (unverified)

  NotLoggedIn --> LoggingIn : start browser PKCE or device code
  TokenExpired --> LoggingIn : re-authenticate
  LockedNeedsVerification --> LoggingIn : re-authenticate after verify
  Error --> LoggingIn : manual re-authenticate

  LoggingIn --> Ok : code/device token exchanged
  LoggingIn --> NotLoggedIn : user cancelled or timeout (was NotLoggedIn)
  LoggingIn --> TokenExpired : user cancelled (was TokenExpired)
  LoggingIn --> LockedNeedsVerification : AADSTS lock/verify error
  LoggingIn --> Error : network/endpoint error

  Ok --> Ok : check / refresh succeeded
  Ok --> RateLimited : HTTP 429 or throttle
  Ok --> TokenExpired : invalid_grant / consent / login required
  Ok --> LockedNeedsVerification : AADSTS50053 / 50057 / 50076 / 53003
  Ok --> Error : transient 5xx / timeout / IMAP error

  RateLimited --> Ok : retry after Retry-After succeeds
  RateLimited --> TokenExpired : refresh rejected on retry
  RateLimited --> Error : transient failure on retry

  Error --> Ok : backoff retry succeeds
  Error --> RateLimited : HTTP 429 on retry
  Error --> TokenExpired : invalid_grant on retry
  Error --> LockedNeedsVerification : lock error on retry

  Ok --> NotLoggedIn : user clicks Sign Out (wipes tokens)
```

### 6.3 Interactive Login Flows
1. **Primary: System Browser + Ephemeral Loopback + PKCE (RFC 8252 + RFC 7636)**
   - Bind `TcpListener::bind("127.0.0.1:0")` to get an OS-assigned ephemeral port.
   - Generate 32-byte random `state` and 64-byte `code_verifier`, compute `S256` `code_challenge`.
   - Build `https://login.microsoftonline.com/common/oauth2/v2.0/authorize` with `client_id`, `response_type=code`, `redirect_uri=http://127.0.0.1:<port>`, `scope=<Graph or IMAP scopes>`, `state`, `code_challenge`, `code_challenge_method=S256`, and `login_hint=<account.email>` (plus `prompt=select_account` when adding a new account without email).
   - Open URL in default macOS browser (`open` / `NSWorkspace`) and also provide a "Copy Login URL" button so users can paste into a specific browser profile or container.
   - Loopback server validates exact `state`, exchanges `code` + `code_verifier` at `/token`, verifies authenticated mailbox email via Graph `/me` (or IMAP/ID token `preferred_username`) and warns if the signed-in email differs from the target row, encrypts and saves tokens, and returns a clean local HTML confirmation page before closing the socket.
   - Timeout: 5 minutes, cancellable at any time.
2. **Fallback: Device Code Flow**
   - `POST https://login.microsoftonline.com/common/oauth2/v2.0/devicecode` with `client_id` and selected scopes.
   - UI shows `verification_uri` (`https://microsoft.com/devicelogin`) and large copyable `user_code` + countdown timer.
   - Background task polls `/token` respecting `interval` and `slow_down` (+5s), handling `authorization_pending`, `expired_token`, and `access_denied`.
   - Ideal for logging into many accounts using separate private browser windows without cookie collisions.

### 6.4 Token Refresh & Concurrency Safety
- Per-account `Arc<tokio::sync::Mutex<()>>` guards token refresh (in-process equivalent of the Worker's D1 lease).
- Reuse cached `access_token` if `access_expires_at - 5 min > now`.
- On refresh: `POST /common/oauth2/v2.0/token` with `grant_type=refresh_token`, `client_id`, `refresh_token`, and **no `scope`**.
- Persist rotated `refresh_token` + new `access_token` + `expires_in` + `scope` in one SQLite transaction before unlocking.
- On mail API HTTP `401` (Graph) or IMAP `NO`/`AUTHENTICATIONFAILED`, force exactly one refresh (only if another task has not already rotated the token) and retry once.

---

## 7. Mail Fetching & Search (`outlook-mail`)

### 7.1 Dual Backend (`MailBackend` Trait)
```rust
#[async_trait]
pub trait MailBackend: Send + Sync {
    async fn list_folders(&self, token: &SecretString, email: &str) -> Result<Vec<RemoteFolder>, MailError>;
    async fn fetch_messages(&self, token: &SecretString, email: &str, folder: &RemoteFolder, top: usize) -> Result<Vec<RemoteMessageMeta>, MailError>;
    async fn fetch_raw_mime(&self, token: &SecretString, email: &str, remote_id: &str, max_bytes: usize) -> Result<Vec<u8>, MailError>;
    async fn search_server(&self, token: &SecretString, email: &str, query: &str, top: usize) -> Result<Vec<RemoteMessageMeta>, MailError>;
}
```
- **`GraphBackend` (Primary)**:
  - Folders: `GET /v1.0/me/mailFolders?$top=50`
  - Messages: `GET /v1.0/me/mailFolders/{id}/messages?$select=id,internetMessageId,subject,from,receivedDateTime,isRead,bodyPreview,hasAttachments,toRecipients,ccRecipients&$orderby=receivedDateTime desc&$top={N}`
  - Raw MIME (lazy on message open): `GET /v1.0/me/messages/{id}/$value` capped at 20 MiB.
  - Server search: `GET /v1.0/me/messages?$search="{escaped}"&$top={N}` with `ConsistencyLevel: eventual`.
  - Retries HTTP 429/503/504 up to 3 attempts honoring `Retry-After` (clamped for interactive calls; escalated to `RateLimited` state with full `Retry-After` for scheduler).
- **`ImapBackend` (Full IMAP XOAUTH2 Support)**:
  - Connects to `outlook.office365.com:993` over TLS (`rustls` with native macOS root certificates).
  - Authenticates via `AUTHENTICATE XOAUTH2` (`base64("user=<email>\x01auth=Bearer <token>\x01\x01")`).
  - Lists folders (`LIST "" "*"`), selects folder (`EXAMINE` read-only so checking does not mark messages read!), fetches newest `N` UIDs (`UID FETCH` `ENVELOPE BODYSTRUCTURE RFC822.SIZE FLAGS` + `BODY.PEEK[TEXT]<0.1024>` for snippet/OTP), fetches full `BODY.PEEK[]` lazily on open (capped at 20 MiB), and supports `UID SEARCH TEXT` / `HEADER` for server search.

### 7.2 MIME Parsing, OTP Detection & Safe HTML Rendering
- Parse RFC 822 MIME in Rust (`mail-parser`), extracting plain text, HTML, recipients, and attachment metadata (`filename`, `content_type`, `size_bytes`).
- Run ported multilingual `detect_otp(subject, snippet_or_text)` (identical logic to `src/otp.ts` + `src/fold.ts`).
- Sanitize HTML with `ammonia` (strict allowlist: semantic text, tables, lists, links; strips `<script>`, `<style>`, `<iframe>`, `<form>`, `<object>`, `<embed>`, inline event handlers, `javascript:`/`data:` links).
- Remote images (`http://`/`https://` `<img>`) are stripped/placeholdered by default; a per-message "Load remote images" button fetches images explicitly if requested.
- Attachments are saved to disk only when the user clicks Download (with sanitized filename, never auto-opened).

### 7.3 Search Architecture (Local FTS5 + Server Search)
1. **Local Search (Instant, < 20ms)**:
   - Queries SQLite `messages_fts` (`MATCH` with prefix matching `term*` and diacritic folding via `fold()`).
   - Supports structured filters: account selector (All or specific account), folder, unread only, OTP/high-priority only, has attachments, date range.
   - Returns ranked matches with snippet highlights across all synced accounts even offline.
2. **Server Search (On-Demand)**:
   - Triggered explicitly by clicking "Search Server" or toggling "Include Server Search" in the Search view.
   - Runs through `outlook-scheduler` respecting `max_concurrent_threads` across the selected account(s) (calls Graph `$search` or IMAP `UID SEARCH`).
   - Merges remote hits into the local cache (`messages` + `messages_fts`) so newly discovered older messages become locally searchable immediately.

---

## 8. Scheduler, Concurrency, and Periodic Checking (`outlook-scheduler`)

### 8.1 Global Concurrency Control (`max_concurrent_threads`)
- Configurable in Settings: integer `1..=64`, default `8`.
- Implemented via a dynamic permit controller (`ConcurrencyLimiter` backed by `tokio::sync::Semaphore` + target capacity atomic + permit reconciliation):
  - Increasing `max_concurrent_threads` immediately adds permits (`add_permits`).
  - Decreasing `max_concurrent_threads` smoothly drains excess permits as in-flight tasks finish without killing active network connections.
- Hard invariants (verified by property & permutation tests):
  1. Active network check workers never exceed `max_concurrent_threads` at any instant.
  2. At most **one** check or token refresh runs per `account_id` at any instant (enforced by per-account `in_flight` set + token mutex).
  3. Manual single-account checks take priority over background periodic ticks.

### 8.2 Periodic Check Settings & Backoff
- **Periodic Check Interval**: Off / 1m / 2m / 5m (default) / 10m / 15m / 30m / 60m, or custom minutes (`1..=1440`).
- **Staggered Jitter**: Accounts are dispatched with small deterministic/random spread so 500 accounts do not fire a thundering herd at second 0.
- **Per-Account Exponential Backoff**:
  - Transient `Error`: `30s -> 60s -> 2m -> 5m -> 15m -> 30m` (cap) with +/-20% jitter; resets to 0 on first `Ok`.
  - `RateLimited`: honors server `Retry-After` strictly (minimum 15s, plus jitter).
  - Non-recoverable auth states (`NotLoggedIn`, `LoggingIn`, `TokenExpired`, `LockedNeedsVerification`): skipped by periodic ticks until user re-authenticates or imports a fresh token.
- **Daily Token Keep-Alive**: Optional toggle (default ON) refreshes `Ok` accounts whose `last_refresh_at` is older than 24 hours so Microsoft sliding refresh windows stay alive even when periodic check is turned off.

---

## 9. Security Architecture

1. **Keychain-Backed Encryption at Rest**:
   - On first launch, `outlook-store` generates a 32-byte cryptographically random Data Encryption Key (DEK) using OS CSPRNG (`getrandom`) and stores it in macOS Keychain under service `com.thuongtin.outlook-desktop`, account `vault-master-dek`, accessibility `kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly` (never synced to iCloud Keychain).
   - Every sensitive column in SQLite (`refresh_token_enc`, `access_token_enc`, optional `password_enc`) is encrypted with **AES-256-GCM** using a fresh random 96-bit nonce and AAD `outlook-desktop:v1:<kind>:<lowercase_email>`, stored as `v1.<base64url(iv)>.<base64url(ciphertext+tag)>` (exact same envelope design as Worker `src/outlook-crypto.ts`).
   - Why a single Keychain master DEK + encrypted SQLite instead of N Keychain items: scales seamlessly to 1,000+ accounts without macOS Keychain lookup latency or repeated Keychain authorization prompts, while keeping atomic SQLite token-rotation transactions.
   - Database directory permissions forced to `0700`, DB/WAL/SHM files forced to `0600`.
2. **Memory & Logging Hygiene**:
   - All tokens and passwords wrapped in `SecretString` (`zeroize::ZeroizeOnDrop`) whose `Debug` and `Display` implementations output `"[REDACTED]"`.
   - Tracing/logging formatter additionally runs a defensive redaction filter scrubbing `M.C...`, `Bearer ...`, `refresh_token=`, and `access_token=` patterns before writing any log line.
   - Zero plaintext tokens or passwords in stdout, stderr, crash logs, SQLite error columns, or UI error banners.
3. **UI Copy & Export Redaction**:
   - Copying an account row copies only `email | status | last_checked | unread_count`.
   - Exporting accounts writes a redacted CSV/JSON summary (no refresh tokens, no access tokens, no passwords).
   - Diagnostics export strips all credentials and message bodies by default.
4. **Code Signing**:
   - Release `.app` bundle signed with `Developer ID Application` (via `SIGN_IDENTITY` environment variable) with hardened runtime (`--options runtime`) and explicit entitlements (`com.apple.security.network.client`, `com.apple.security.network.server` solely for local `127.0.0.1` OAuth loopback callback, keychain access group).

---

## 10. UI Design & Mockups

Mockups (clean native macOS aesthetic, rendered at 2x Retina in `docs/desktop/mockups/`):
1. [01-accounts.png](mockups/01-accounts.png): **Accounts & Status** - unified sidebar, filter pills for all 7 states, virtualized account table with status badges, unread/OTP counts, inline `Check` / `Sign in` actions, live concurrency status bar (`6/8 threads`), and toast notification.
2. [02-import-dialog.png](mockups/02-import-dialog.png): **Import Accounts & Interactive Login** - modal dialog accepting `outlook.txt` paste or file pick, auto-detecting with-token vs without-token lines, masked secret preview, Skip-existing default vs Replace toggle, plus Device Code / Browser Login progress state.
3. [03-mailbox.png](mockups/03-mailbox.png): **Mailbox & Message Reader** - 3-pane native macOS layout (Accounts/Folders | Virtualized Message List with unread dots and OTP tags | Sanitized Message Reader with One-Click Copy OTP card, "Remote images blocked" bar, and attachment chips).
4. [04-search.png](mockups/04-search.png): **Global Search** - instant FTS5 search bar with filters (Account, Folder, OTP Only, Has Attachments), "Include Server Search" toggle, highlighted match snippets, and right-hand preview pane.
5. [05-settings.png](mockups/05-settings.png): **Settings** - Periodic check interval & jitter, Max concurrent threads (`1..64`) slider/stepper, Sync depth & keep-alive, Protocol preference (Auto / Graph / IMAP XOAUTH2), Keychain Vault status, and Redacted Export.
6. [06-command-palette.png](mockups/06-command-palette.png): **Quick Command Palette (`Cmd+K` / `Ctrl+K`)** - fuzzy search across 10,000+ accounts, current-account folders, screens, actions, recent items at the top, and an inline `Search Mail` mode toggle (`/`).
7. [07-search-autocomplete.png](mockups/07-search-autocomplete.png): **Search Autocomplete & Query Operators** - live debounced FTS5 search-as-you-type with indexed sender/recipient completions (`contact_index`), all 10 structured operators, recent searches with `Clear recent`, and `Tab` completion.
8. [08-app-icon-preview.png](mockups/08-app-icon-preview.png): **Original App Icon** - macOS Big Sur+ rounded-square open-envelope icon (`AppIcon.icns` 16–1024px @1x/@2x, Windows `AppIcon.ico` 16/24/32/48/64/256px) verified on light and dark surfaces.

### 10.1 Keyboard Shortcuts

All bindings are registered in `outlook-app::keybindings` after `gpui_kit::init` using platform-appropriate modifiers (`Cmd` on macOS, `Ctrl` on Windows/Linux) and contextual descendant predicates (`OutlookPalette > Input`, `OutlookSearchAutocomplete > Input`) to avoid collisions with `gpui-kit` single-line `Input` Emacs bindings (`Ctrl+K`, `Ctrl+F` on macOS) and macOS system defaults.

| Shortcut (macOS) | Shortcut (Windows/Linux) | Scope | Action |
|---|---|---|---|
| `Cmd+K` | `Ctrl+K` | Global (every screen) | Toggle Quick Command Palette (accounts, folders, screens, actions, mail search) |
| `Cmd+F` | `Ctrl+F` | Global (every screen) | Focus active screen filter or Search box (opens Mailbox picker on Mailbox tab) |
| `Cmd+R` | `Ctrl+R` | Global (every screen) | Check current account (or all eligible accounts if none selected) |
| `Esc` | `Esc` | Global / Overlay | Close top-most popup (Command Palette → Autocomplete dropdown → Import Modal → Mailbox Picker → Quick Add) |
| `↑` / `↓` | `↑` / `↓` | Palette / Autocomplete | Move highlight up/down through ranked results or suggestions |
| `Enter` | `Enter` | Palette / Autocomplete | Execute highlighted item or run mail search |
| `Tab` | `Tab` | Autocomplete / Palette Mail Mode | Accept highlighted operator, sender, recipient, account, folder, or recent search |
| `/` | `/` | Command Palette (leading char) | Switch palette directly into Mail Search autocomplete mode |

### 10.2 Search Query Operators & Indexed Autocomplete (`schema_version = 2`)

- **Supported operators** (parsed and canonically round-tripped in `outlook-core::search_query`, wired into SQLite queries in `outlook-store::search`):
  `from:`, `to:`, `subject:`, `has:attachment`, `is:unread`, `has:otp`, `account:`, `folder:`, `before:YYYY-MM-DD`, `after:YYYY-MM-DD`.
- **Indexed contact completion (`contact_index` + `message_recipients`)**:
  Deduplicated per-role contact index with B-tree indexes `(role, email COLLATE NOCASE)` and `(role, display_name COLLATE NOCASE)` so sender/recipient autocomplete stays sub-millisecond with 100k+ stored messages, paired with 80ms/160ms UI debouncing and strict result caps.
- **Local persistence**:
  Recent searches (`recent_searches` table, capped at 25, clearable from the dropdown) and recent palette targets (`palette_recents` table, capped at 20) persist locally in `mailbox.db`.

---

## 11. Error Handling & Edge Cases

- **Clock skew / expired access token**: 5-minute refresh margin + single forced refresh on 401.
- **Rotated token race**: per-account mutex + atomic SQLite update ensures only one refresh runs per account; if app quits mid-request, `next_retry_at` and stored token remain consistent (SQLite WAL).
- **Partial network outage**: accounts fail into `Error` with capped exponential backoff; UI shows aggregate banner without spamming per-account toasts.
- **Wrong account signed in during browser OAuth**: compares signed-in address against expected account row; prompts user to either create/update the signed-in account or retry in an incognito window (never silently overwrites another account's token).
- **Large MIME messages (> 20 MiB)**: refuses full download into memory, shows metadata + warning badge.
- **Corrupted or missing Keychain DEK**: app refuses to overwrite vault silently, shows clear recovery modal explaining how to unlock Keychain or reset vault.

---

## 12. Test Plan

### 12.1 Automated Unit & Property Tests (CPU-friendly: `CARGO_BUILD_JOBS=4 RUST_TEST_THREADS=4 nice -n 15`)
- **Import Parser (`outlook-core`)**:
  - Unit tests for all 7 supported formats (with/without token, CRLF/LF, BOM, comments, duplicates, invalid email, invalid token prefix/length, wrong client ID).
  - Property tests (`proptest`): arbitrary malformed/fuzzed input never panics, never leaks secrets in error messages, valid lines round-trip deterministically.
- **Login State Machine (`outlook-core` / `outlook-auth`)**:
  - Exhaustive transition table tests + permutation/property tests verifying every `(state, event)` sequence obeys invariants (e.g., `NotLoggedIn`/`TokenExpired`/`LockedNeedsVerification` are never auto-polled; `RateLimited` always carries `next_retry_at`; `SignOut` clears tokens and moves to `NotLoggedIn`).
- **Token Refresh & Rotation (`outlook-auth`)**:
  - Mock HTTP server (`wiremock`) verifying: no `scope` sent on refresh, rotated `refresh_token` persisted atomically, concurrent refresh requests for the same account coalesce to exactly 1 HTTP call, 401 triggers exactly 1 forced refresh retry, `AADSTS` codes classify accurately into `TokenExpired` vs `LockedNeedsVerification` vs `RateLimited` vs `Error`.
  - Loopback PKCE test: real ephemeral `127.0.0.1:0` server verifies `state` mismatch rejection, valid `code` + `code_verifier` exchange, and clean timeout/cancellation.
- **Scheduler (`outlook-scheduler`)**:
  - Deterministic concurrency & permutation tests (using mock clock + barriers): verifies active worker count NEVER exceeds `max_concurrent_threads` across 100+ accounts, dynamic limit resize (up and down), per-account mutual exclusion, manual check preemption over background ticks, `Retry-After` enforcement, and exponential backoff progression.
- **Store, FTS5 & Vault (`outlook-store`)**:
  - AES-256-GCM round-trip, wrong-AAD rejection (cross-account ciphertext swap fails!), SQLite migrations, FTS5 Vietnamese/multilingual diacritic-folded search, `SecretString` debug redaction assertions.
- **Mail Backends & OTP (`outlook-mail`, `outlook-core`)**:
  - Graph mock tests (pagination/top, raw MIME limit, 429 retry, `$search`).
  - IMAP XOAUTH2 framing unit tests + mock TLS IMAP server test (`AUTHENTICATE XOAUTH2`, `EXAMINE`, `UID FETCH`, `UID SEARCH`).
  - OTP detector parity tests matching all test vectors from Worker `src/otp.ts`.
  - HTML sanitizer tests verifying `<script>`, `onerror`, `javascript:`, `<form>`, and remote `<img>` blocking.

### 12.2 Quality Gates & GUI Verification
- `cargo fmt --all -- --check`
- `cargo clippy --workspace --all-targets -- -D warnings`
- `CARGO_BUILD_JOBS=4 RUST_TEST_THREADS=4 nice -n 15 cargo test --workspace`
- **GUI & screenshot verification**: executed inside an isolated macOS VM, verifying startup, account import dialog, status badges, mailbox view, search, settings, and clean exit, plus capturing PR screenshots.
- **Signing verification**: `codesign --verify --deep --strict` and `spctl --assess` on the signed `.app` bundle using `Developer ID Application` (via `SIGN_IDENTITY` environment variable).

---

## 13. Approved Decisions (Locked 2026-12-21)

1. **Vault key storage model (Approved: Option A)**: Store one 32-byte master DEK in macOS Keychain (`AfterFirstUnlockThisDeviceOnly`) and encrypt per-account tokens/passwords in SQLite (`rusqlite` with `bundled` feature and FTS5) with AES-256-GCM + per-email AAD.
2. **Imported passwords on `email|password` lines (Approved: Option A)**: Discard passwords by default (matching the Worker), with an explicit off-by-default checkbox in the Import Dialog to store passwords encrypted in the Vault as a login copy helper.
3. **Default protocol for new interactive logins (Approved: Option A)**: Default to **Microsoft Graph** for new interactive logins, with full **IMAP XOAUTH2** (`outlook.office365.com:993`) auto-selected for IMAP-scoped imported tokens and selectable in Settings.
4. **Workspace layout**: Standalone Cargo workspace.

## Native desktop notifications

The scheduler publishes newly inserted inbox message notices with a standalone `AccountChecked` or with `BatchFinished` for periodic, all-account, and selected-account checks. Intermediate batch account events only refresh the UI. The SQLite uniqueness constraint on account/remote ID prevents repeat sync alerts across launches, and an indexed lookup skips alternate remote IDs for the same cached mailbox and Internet Message-ID. A bounded in-process window additionally suppresses event replays. The same code value in an unrelated new message is not treated as a duplicate.

The policy applies the persisted preferences first, then puts OTPs ahead of high-priority security messages and ordinary mail. More than three eligible messages produce one summary with message, mailbox, and OTP counts. Individual notifications include only the detected code, mailbox number, and a sanitized sender domain, never subject, body, display name, or vault credentials.

`AppSettings` adds `notifications_enabled` (on), `notify_otp_only` (off), and `notify_sound` (on) with per-field serde defaults for older SQLite JSON. The Notifications card also has an explicit test action with synthetic content.

macOS uses [UNUserNotificationCenter](https://developer.apple.com/documentation/usernotifications/unusernotificationcenter) only from the verified signed app bundle. It requests permission at startup when enabled, or on enable/test. OS settings control actual banner, list, preview, and sound presentation. Unbundled, unsupported, and unit-test builds make no native request. Fixture launches suppress automatic delivery and require `--allow-test-notification` for the test button. Windows uses WinRT Toast and requires a Start Menu shortcut registered to `ThuongTin.OutlookDesktop` ([Microsoft registration guide](https://learn.microsoft.com/en-us/windows/win32/shell/enable-desktop-toast-with-appusermodelid)). This is local delivery after application sync, not APNs/WNS or an app-closed background service.
