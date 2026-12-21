#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

extern crate gpui_kit as gpui;

mod autocomplete;
mod bridge;
mod bridge_login;
#[cfg(test)]
mod icon_tests;
mod import_state;
mod keybindings;
mod notifications;
mod palette;
mod state;
mod state_interactions;
mod views;

use std::path::PathBuf;
use std::sync::Arc;

use gpui_kit::*;
use outlook_auth::{OAuthEndpoints, TokenManager};
use outlook_core::import::{ImportParseOptions, parse_import_text};
use outlook_core::{AccountStateSnapshot, AccountStatus, EmailAddress, THUNDERBIRD_CLIENT_ID};
use outlook_scheduler::{AccountSyncEngine, MailScheduler, SyncBackends};
use outlook_store::{
    InMemoryKeyProvider, KeychainKeyProvider, NewStoredMessage, Store, UpsertFolderInput,
    VaultCrypto,
};
use tokio::sync::watch;

use crate::bridge::BackendHandle;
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
            "--demo-seed" => {
                opts.demo_seed = true;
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
        let _ = store.record_recent_search("from:noreply@github.com has:otp", now - 60_000);
        let _ = store.record_recent_search("is:unread has:attachment", now - 300_000);
        let _ = store.record_palette_recent(&format!("account:{}", alex.id), now - 30_000);
        let _ = store.record_palette_recent("screen:search", now - 90_000);
        let _ = store.mark_account_checked(alex.id, now - 12_000, true);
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
    let crypto = if opts.use_test_vault {
        VaultCrypto::from_provider(&InMemoryKeyProvider::from_bytes([0x5A; 32]))?
    } else {
        let kc = KeychainKeyProvider::default();
        VaultCrypto::from_provider(&kc)?
    };

    let store = if let Some(path) = opts.db_path.clone() {
        Store::open(&path, crypto)?
    } else if opts.use_test_vault {
        Store::open_in_memory(crypto)?
    } else {
        Store::open(&default_db_path(), crypto)?
    };

    if opts.demo_seed {
        seed_demo_data(&store);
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

    let native_notifications = notifications::NativeNotifications::new(
        opts.demo_seed || opts.use_test_vault,
        opts.allow_test_notification,
    );
    let backend = BackendHandle::new(
        rt.clone(),
        store,
        tokens,
        scheduler.clone(),
        native_notifications,
    );

    let (shutdown_tx, shutdown_rx) = watch::channel(false);
    if !opts.demo_seed {
        let _guard = rt.enter();
        let _handle = scheduler.spawn_periodic_loop(shutdown_rx);
    }

    gpui_kit::application()
        .with_assets(gpui_kit::assets::AllAssets)
        .run(move |cx| {
            gpui_kit::init(cx);
            keybindings::register_keybindings(cx);
            if settings.notifications_enabled {
                native_notifications.authorize();
            }
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                    None,
                    size(px(1280.), px(800.)),
                    cx,
                ))),
                titlebar: Some(TitlebarOptions {
                    title: Some("Outlook Desktop".into()),
                    appears_transparent: false,
                    ..Default::default()
                }),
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
