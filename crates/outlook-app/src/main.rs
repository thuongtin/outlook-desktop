#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

extern crate gpui_kit as gpui;

mod account_selection;
mod account_view;
#[cfg(target_os = "macos")]
mod app_menu;
mod autocomplete;
mod bridge;
mod bridge_login;
mod bridge_send;
mod compose_state;
mod demo_bodies;
mod demo_replies;
mod feedback;
mod file_dialog;
#[cfg(test)]
mod icon_tests;
mod import_state;
mod keybindings;
mod mailbox_window;
mod notifications;
mod palette;
mod rule_tree;
mod rules_state;
mod state;
mod state_interactions;
mod ui;
mod views;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use gpui_kit::component::{Theme, ThemeMode};
use gpui_kit::*;
use outlook_auth::{OAuthEndpoints, TokenManager};
use outlook_core::import::{ImportParseOptions, parse_import_text};
use outlook_core::{
    AccountStateSnapshot, AccountStatus, EmailAddress, InstanceLock, McpAccessLevel,
    THUNDERBIRD_CLIENT_ID,
};
use outlook_mail::{GraphSender, SmtpSender};
use outlook_scheduler::{AccountSyncEngine, MailScheduler, MailSenders, SendService, SyncBackends};
use outlook_store::{
    InMemoryKeyProvider, KeychainKeyProvider, NewStoredMessage, Store, UpsertFolderInput,
    VaultCrypto,
};
use tokio::sync::watch;

use crate::bridge::BackendHandle;
use crate::bridge_send::{HeaderSource, ReplyController};
use crate::state::{LaunchOptions, NavTab, OutlookAppView};

fn default_db_path() -> PathBuf {
    #[cfg(target_os = "windows")]
    {
        let base = std::env::var_os("LOCALAPPDATA")
            .or_else(|| std::env::var_os("USERPROFILE"))
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("."));
        base.join("OutlookDesktop").join("mailbox.db")
    }
    #[cfg(not(target_os = "windows"))]
    {
        let home = std::env::var_os("HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("."));
        home.join("Library")
            .join("Application Support")
            .join("OutlookDesktop")
            .join("mailbox.db")
    }
}

fn parse_launch_options() -> LaunchOptions {
    let mut opts = LaunchOptions::default();
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--db" => {
                if let Some(p) = args.next() {
                    opts.db_path = Some(PathBuf::from(p));
                }
            }
            "--test-vault" => {
                opts.use_test_vault = true;
            }
            "--demo-history" => {
                opts.demo_history = true;
                opts.use_test_vault = true;
                opts.demo_seed = true;
            }
            "--demo-seed" => {
                opts.demo_seed = true;
            }
            "--window-size" => {
                opts.window_size = args.next().and_then(|v| {
                    let (w, h) = v.split_once('x')?;
                    Some((w.parse().ok()?, h.parse().ok()?))
                });
            }
            "--scroll-y" => {
                opts.scroll_y = args.next().and_then(|v| v.parse().ok());
            }
            "--theme" => {
                opts.theme = args.next();
            }
            "--demo-telegram" => {
                opts.demo_telegram = args.next();
            }
            "--demo-rules" => {
                opts.demo_rules = args.next();
            }
            "--allow-test-notification" => {
                opts.allow_test_notification = true;
            }
            "--import-modal" => {
                opts.open_import_modal = true;
            }
            "--open-palette" => {
                opts.open_palette = true;
            }
            "--palette-mail-search" => {
                opts.open_palette = true;
                opts.palette_mail_search = true;
            }
            "--palette-query" => {
                if let Some(q) = args.next() {
                    opts.palette_query = Some(q);
                }
            }
            "--search-query" => {
                if let Some(q) = args.next() {
                    opts.search_query = Some(q);
                }
            }
            "--open-autocomplete" => {
                opts.open_autocomplete = true;
            }
            "--tab" => {
                if let Some(tab) = args.next() {
                    opts.initial_tab = match tab.as_str() {
                        "mailbox" => NavTab::Mailbox,
                        "search" => NavTab::Search,
                        "rules" => NavTab::Rules,
                        "settings" => NavTab::Settings,
                        _ => NavTab::Accounts,
                    };
                }
            }
            _ => {}
        }
    }
    opts
}

/// `--appearance light|dark` pins the theme for screenshots and QA; without
/// it the app follows the system appearance.
fn appearance_override(args: impl Iterator<Item = String>) -> Option<ThemeMode> {
    let value = args.skip_while(|arg| arg != "--appearance").nth(1)?;
    match value.as_str() {
        "light" => Some(ThemeMode::Light),
        "dark" => Some(ThemeMode::Dark),
        _ => None,
    }
}

fn seed_demo_data(store: &Store) {
    let now = outlook_scheduler::scheduler::now_epoch_ms();
    let sample_tok = "M.C501_BAY_demo_non_functional_token_0123456789abcdef";
    let input = format!(
        "alex.chen@outlook.com|demo|{sample_tok}|{THUNDERBIRD_CLIENT_ID}|r1\n\
         maya.lin@hotmail.com|demo|{sample_tok}|{THUNDERBIRD_CLIENT_ID}|r2\n\
         dev.ops.alerts@outlook.com|demo|{sample_tok}|{THUNDERBIRD_CLIENT_ID}|r3\n\
         jordan.wu@outlook.com\n\
         nina.tran@hotmail.com|demo|{sample_tok}|{THUNDERBIRD_CLIENT_ID}|r4\n\
         omar.farid@outlook.com|demo|{sample_tok}|{THUNDERBIRD_CLIENT_ID}|r5\n\
         liam.park@hotmail.com|demo|{sample_tok}|{THUNDERBIRD_CLIENT_ID}|r6\n\
         sara.ng@outlook.com|demo|{sample_tok}|{THUNDERBIRD_CLIENT_ID}|r7\n"
    );
    let parsed = parse_import_text(&input, ImportParseOptions::default());
    let _ = store.import_accounts(&parsed.accounts, false, now);

    if let Ok(Some(acct)) = store.get_account_by_email("nina.tran@hotmail.com") {
        let _ = store.update_account_state(
            acct.id,
            &AccountStateSnapshot {
                status: AccountStatus::TokenExpired,
                previous_status: AccountStatus::TokenExpired,
                has_refresh_token: true,
                consecutive_errors: 1,
                next_retry_at: None,
                last_error_code: Some("invalid_grant".into()),
                last_error_message: Some("AADSTS700082: Refresh token expired".into()),
            },
            now,
        );
    }
    if let Ok(Some(acct)) = store.get_account_by_email("omar.farid@outlook.com") {
        let _ = store.update_account_state(
            acct.id,
            &AccountStateSnapshot {
                status: AccountStatus::LockedNeedsVerification,
                previous_status: AccountStatus::LockedNeedsVerification,
                has_refresh_token: true,
                consecutive_errors: 1,
                next_retry_at: None,
                last_error_code: Some("AADSTS50053".into()),
                last_error_message: Some("Account locked or requires verification".into()),
            },
            now,
        );
    }
    if let Ok(Some(acct)) = store.get_account_by_email("liam.park@hotmail.com") {
        let _ = store.update_account_state(
            acct.id,
            &AccountStateSnapshot {
                status: AccountStatus::RateLimited,
                previous_status: AccountStatus::RateLimited,
                has_refresh_token: true,
                consecutive_errors: 1,
                next_retry_at: Some(now + 45_000),
                last_error_code: Some("mail_429".into()),
                last_error_message: Some("Microsoft Graph throttled (Retry-After 45s)".into()),
            },
            now,
        );
    }
    if let Ok(Some(acct)) = store.get_account_by_email("sara.ng@outlook.com") {
        let _ = store.update_account_state(
            acct.id,
            &AccountStateSnapshot {
                status: AccountStatus::Error,
                previous_status: AccountStatus::Error,
                has_refresh_token: true,
                consecutive_errors: 2,
                next_retry_at: Some(now + 120_000),
                last_error_code: Some("network_error".into()),
                last_error_message: Some("Connection timed out".into()),
            },
            now,
        );
    }

    if let Ok(Some(alex)) = store.get_account_by_email("alex.chen@outlook.com")
        && let Ok(fid) = store.upsert_folder(
            &UpsertFolderInput {
                account_id: alex.id,
                remote_id: "inbox".into(),
                display_name: "Inbox".into(),
                well_known_role: Some("inbox".into()),
                unread_count: 2,
                total_count: 3,
                imap_uidvalidity: None,
                imap_last_uid: None,
            },
            now,
        )
    {
        let _ = store.upsert_message(&NewStoredMessage {
            account_id: alex.id,
            folder_id: fid,
            remote_id: "demo-1".into(),
            internet_message_id: "<demo-1@microsoft.com>".into(),
            received_at: now - 120_000,
            first_seen_at: now - 120_000,
            subject: "Your single-use security code".into(),
            sender_name: "Microsoft Account Team".into(),
            sender_email: "account-security-noreply@accountprotection.microsoft.com".into(),
            to_recipients: vec![EmailAddress {
                name: "Alex Chen".into(),
                address: "alex.chen@outlook.com".into(),
            }],
            cc_recipients: vec![],
            snippet: "Use single-use code 854610 to verify your Microsoft sign-in.".into(),
            otp_code: Some("854610".into()),
            priority: "high".into(),
            is_read: false,
            has_attachments: false,
            size_bytes: 2048,
        });
        let _ = store.upsert_message(&NewStoredMessage {
            account_id: alex.id,
            folder_id: fid,
            remote_id: "demo-2".into(),
            internet_message_id: "<demo-2@github.com>".into(),
            received_at: now - 600_000,
            first_seen_at: now - 600_000,
            subject: "[GitHub] Sudo mode verification".into(),
            sender_name: "GitHub".into(),
            sender_email: "noreply@github.com".into(),
            to_recipients: vec![EmailAddress {
                name: "Alex Chen".into(),
                address: "alex.chen@outlook.com".into(),
            }],
            cc_recipients: vec![],
            snippet: "Please enter verification code 492018 to confirm sudo access.".into(),
            otp_code: Some("492018".into()),
            priority: "high".into(),
            is_read: false,
            has_attachments: false,
            size_bytes: 1840,
        });
        let _ = store.upsert_message(&NewStoredMessage {
            account_id: alex.id,
            folder_id: fid,
            remote_id: "demo-3".into(),
            internet_message_id: "<demo-3@cloudflare.com>".into(),
            received_at: now - 3_600_000,
            first_seen_at: now - 3_600_000,
            subject: "New login from macOS arm64".into(),
            sender_name: "Cloudflare".into(),
            sender_email: "no-reply@notify.cloudflare.com".into(),
            to_recipients: vec![EmailAddress {
                name: "Alex Chen".into(),
                address: "alex.chen@outlook.com".into(),
            }],
            cc_recipients: vec![],
            snippet: "We noticed a sign-in to your Cloudflare dashboard from macOS.".into(),
            otp_code: None,
            priority: "normal".into(),
            is_read: true,
            has_attachments: true,
            size_bytes: 3120,
        });
        let _ = store.upsert_folder(
            &UpsertFolderInput {
                account_id: alex.id,
                remote_id: "junk".into(),
                display_name: "Junk Email".into(),
                well_known_role: Some("junk".into()),
                unread_count: 1,
                total_count: 1,
                imap_uidvalidity: None,
                imap_last_uid: None,
            },
            now,
        );
        demo_bodies::seed(store, alex.id, fid);
        let _ = store.record_recent_search("from:noreply@github.com has:otp", now - 60_000);
        let _ = store.record_recent_search("is:unread has:attachment", now - 300_000);
        let _ = store.record_palette_recent(&format!("account:{}", alex.id), now - 30_000);
        let _ = store.record_palette_recent("screen:search", now - 90_000);
        let _ = store.mark_account_checked(alex.id, now - 12_000, true);
    }
}

/// Takes the single-instance lock and marks sends interrupted by a previous run.
fn claim_instance(db_path: &Path, store: &Store) -> Option<InstanceLock> {
    match InstanceLock::try_acquire(db_path) {
        Ok(Some(lock)) => {
            if let Err(err) = store.recover_interrupted_sends(chrono::Utc::now().timestamp_millis())
            {
                tracing::warn!("could not recover interrupted sends: {err}");
            }
            Some(lock)
        }
        Ok(None) => {
            tracing::warn!("another instance owns background tasks for this database");
            None
        }
        Err(err) => {
            tracing::warn!("could not take the instance lock: {err}");
            None
        }
    }
}

fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .init();

    if std::env::args()
        .skip(1)
        .any(|a| a == "--self-test-keychain")
    {
        outlook_store::self_test_keychain()?;
        println!("Keychain self-test passed.");
        return Ok(());
    }

    let opts = parse_launch_options();
    anyhow::ensure!(
        !opts.demo_history || opts.db_path.is_none(),
        "--demo-history requires an in-memory store. Omit --db."
    );
    let crypto = if opts.use_test_vault {
        VaultCrypto::from_provider(&InMemoryKeyProvider::from_bytes([0x5A; 32]))?
    } else {
        let kc = KeychainKeyProvider::default();
        VaultCrypto::from_provider(&kc)?
    };

    let db_path = opts
        .db_path
        .clone()
        .or_else(|| (!opts.use_test_vault).then(default_db_path));
    let store = match &db_path {
        Some(path) => Store::open(path, crypto)?,
        None => Store::open_in_memory(crypto)?,
    };
    // Held until exit: only this instance may resume or send replies.
    let offline = opts.demo_seed || opts.use_test_vault;
    let lock_path = db_path.clone().unwrap_or_else(|| {
        std::env::temp_dir().join(format!("outlook-demo-{}.db", std::process::id()))
    });
    let instance_lock = claim_instance(&lock_path, &store).map(Arc::new);

    // Read before the lock moves into the reply controller.
    let owns_lock = instance_lock.is_some();

    if opts.demo_seed {
        seed_demo_data(&store);
        if opts.demo_history {
            demo_bodies::history(&store)?;
        }
        if let Some(state) = &opts.demo_telegram {
            bridge::seed_demo_telegram(&store, state);
        }
        if let Some(state) = &opts.demo_rules {
            bridge::seed_demo_rules(&store, state);
        }
        if opts.use_test_vault {
            let now = outlook_scheduler::scheduler::now_epoch_ms();
            demo_replies::seed_token(&store, "alex.chen@outlook.com", now);
        }
    }

    let settings = store.load_settings().unwrap_or_default();
    let rt = Arc::new(
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(4)
            .enable_all()
            .build()?,
    );

    let tokens = TokenManager::new(store.clone(), OAuthEndpoints::default())?;
    let backends = SyncBackends::production()?;
    let engine = Arc::new(AccountSyncEngine::new(
        store.clone(),
        tokens.clone(),
        backends,
    ));
    let scheduler = MailScheduler::new(store.clone(), engine, settings.max_concurrent_threads);

    let replies = if offline {
        demo_replies::controller(store.clone(), instance_lock)?
    } else {
        let service = match instance_lock {
            Some(lock) => {
                let senders = MailSenders {
                    graph: Arc::new(GraphSender::production().map_err(anyhow::Error::msg)?),
                    imap: Arc::new(SmtpSender::production().map_err(anyhow::Error::msg)?),
                };
                Some(Arc::new(SendService::new(
                    store.clone(),
                    tokens.clone(),
                    senders,
                    lock,
                )))
            }
            None => None,
        };
        let headers = HeaderSource::Server {
            scheduler: Arc::new(scheduler.clone()),
        };
        ReplyController::new(store.clone(), service, headers)
    };

    let native_notifications =
        notifications::NativeNotifications::new(offline, opts.allow_test_notification);
    let mut backend = BackendHandle::new(
        rt.clone(),
        store,
        tokens,
        scheduler.clone(),
        native_notifications,
        replies,
    );

    if let Some(path) = &db_path
        && let Ok(path) = std::path::absolute(path)
        && let Some(data_dir) = path.parent()
    {
        let default_dir = default_db_path().parent() == Some(data_dir);
        backend.start_mcp(data_dir, default_dir, offline, owns_lock);
    }

    let (shutdown_tx, shutdown_rx) = watch::channel(false);
    if !opts.demo_seed {
        let _guard = rt.enter();
        let _handle = scheduler.spawn_periodic_loop(shutdown_rx.clone());
    }
    if owns_lock && !offline {
        backend.start_notification_workers(shutdown_rx);
    }

    gpui_kit::application()
        .with_assets(gpui_kit::assets::AllAssets)
        .run(move |cx| {
            gpui_kit::init(cx);
            ui::theme::install(cx);
            if let Some(mode) = appearance_override(std::env::args()) {
                Theme::change(mode, None, cx);
            }
            feedback::configure_toasts(cx);
            keybindings::register_keybindings(cx);
            // Screenshots: pick a theme without changing the system appearance.
            match opts.theme.as_deref() {
                Some("light") => Theme::change(ThemeMode::Light, None, cx),
                Some("dark") => Theme::change(ThemeMode::Dark, None, cx),
                _ => {}
            }
            if settings.notifications_enabled {
                native_notifications.authorize();
            }
            if backend.mcp_status().level == McpAccessLevel::ReadDraftAndSend {
                backend.authorize_reply_notifications();
            }
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                    None,
                    {
                        let (w, h) = opts.window_size.unwrap_or((1280., 800.));
                        size(px(w), px(h))
                    },
                    cx,
                ))),
                titlebar: Some(TitlebarOptions {
                    title: Some("Outlook Desktop".into()),
                    appears_transparent: true,
                    // Centered in the 48px top bar.
                    traffic_light_position: Some(point(px(16.), px(17.))),
                }),
                // The top bar moves the window itself.
                app_owns_titlebar_drag: true,
                ..Default::default()
            };

            let backend_for_win = backend.clone();
            let opts_for_win = opts.clone();
            gpui_kit::open_window(options, cx, move |window, cx| {
                cx.new(|cx| OutlookAppView::new(backend_for_win, opts_for_win, window, cx))
            })
            .detach_and_log_err(cx);
        });

    let _ = shutdown_tx.send(true);
    Ok(())
}
