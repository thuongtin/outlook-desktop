//! MCP access: owns the local IPC server and describes the sidecar to clients.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use outlook_core::{InstanceLock, McpAccessLevel, OutgoingState, ReplyMode};
use outlook_ipc::{BodyLoader, Handlers, IpcServer, ReplyActions, ServerSecret};
use outlook_scheduler::MailScheduler;
use outlook_store::{McpConfig, NewOutgoing};

use super::BackendHandle;
use crate::bridge_send::{ReplyController, SendAction};
use crate::notifications::NativeNotifications;

struct SchedulerLoader(MailScheduler);

#[async_trait]
impl BodyLoader for SchedulerLoader {
    async fn load_body(&self, message_id: i64) -> Result<(), ()> {
        // Not `trigger_load_message_body`: that one cancels the reader's download.
        self.0
            .load_message_body(message_id, false)
            .await
            .map(|_| ())
            .map_err(|_| ())
    }
}

/// Demo and test data have no server to download from.
struct NoDownload;

#[async_trait]
impl BodyLoader for NoDownload {
    async fn load_body(&self, _message_id: i64) -> Result<(), ()> {
        Err(())
    }
}

struct McpReplies {
    replies: ReplyController,
    notifications: NativeNotifications,
}

#[async_trait]
impl ReplyActions for McpReplies {
    async fn compose(&self, message_id: i64, mode: ReplyMode) -> Result<NewOutgoing, ()> {
        self.replies.compose(message_id, mode).await.map_err(|_| ())
    }

    async fn send(&self, draft_id: i64, revision: i64) {
        // The same guarded path as the Send button; the row records the outcome.
        let _ = self.replies.run(SendAction::Send, draft_id, revision).await;
    }

    fn sent_via_mcp(&self, state: OutgoingState) {
        self.notifications.mcp_reply(state);
    }
}

/// Only one window may change the MCP setting and hold the endpoint.
const OTHER_WINDOW: &str = "Another window of this app is in charge of this database. Change MCP \
     access and copy the client config there.";
const FOLDER_TAKEN: &str = "Another window already serves MCP for a different database in this \
     folder. Close it and restart this one to use MCP here.";
const UNAVAILABLE: &str = "MCP is not available in this window.";

/// The endpoint file is per directory, so ownership is too: a second database in
/// the same directory must not remove or replace the first one's endpoint.
fn claim_endpoint(data_dir: &Path, owns_database: bool) -> Result<InstanceLock, &'static str> {
    if !owns_database {
        return Err(OTHER_WINDOW);
    }
    match InstanceLock::try_acquire(&data_dir.join("mcp-ipc")) {
        Ok(Some(lock)) => Ok(lock),
        Ok(None) => Err(FOLDER_TAKEN),
        Err(err) => {
            tracing::warn!("mcp unavailable: {err}");
            Err(UNAVAILABLE)
        }
    }
}

/// What this window knows about MCP, whether or not it serves it.
#[derive(Clone, Default)]
pub struct McpState {
    /// Set when the database is not in the default directory.
    custom_dir: Option<PathBuf>,
    unavailable: Option<&'static str>,
    host: Option<Arc<McpHost>>,
}

/// Present only in the window that serves MCP.
pub struct McpHost {
    data_dir: PathBuf,
    _lock: InstanceLock,
    secret: ServerSecret,
    handlers: Handlers,
    server: Mutex<Option<IpcServer>>,
}

pub struct McpStatus {
    pub level: McpAccessLevel,
    /// Why this window cannot change or serve MCP access.
    pub unavailable: Option<&'static str>,
    pub listening: bool,
}

impl BackendHandle {
    pub fn start_mcp(
        &mut self,
        data_dir: &Path,
        default_dir: bool,
        offline: bool,
        owns_database: bool,
    ) {
        self.mcp = McpState {
            custom_dir: (!default_dir).then(|| data_dir.to_owned()),
            unavailable: Some(UNAVAILABLE),
            host: None,
        };
        let lock = match claim_endpoint(data_dir, owns_database) {
            Ok(lock) => lock,
            Err(reason) => {
                self.mcp.unavailable = Some(reason);
                return;
            }
        };
        let loader: Arc<dyn BodyLoader> = if offline {
            Arc::new(NoDownload)
        } else {
            Arc::new(SchedulerLoader(self.scheduler.clone()))
        };
        let secret = match ServerSecret::generate() {
            Ok(secret) => secret,
            Err(err) => {
                tracing::warn!("mcp unavailable: {err}");
                return;
            }
        };
        IpcServer::clean_up(data_dir);
        self.mcp.unavailable = None;
        self.mcp.host = Some(Arc::new(McpHost {
            data_dir: data_dir.to_owned(),
            _lock: lock,
            secret,
            handlers: Handlers::new(
                self.store.clone(),
                loader,
                Arc::new(McpReplies {
                    replies: self.replies.clone(),
                    notifications: self.native_notifications,
                }),
            ),
            server: Mutex::new(None),
        }));
        if let Err(err) = self.apply_mcp_level() {
            tracing::warn!("{err}");
        }
    }

    /// Opens or closes the socket to match the stored level.
    fn apply_mcp_level(&self) -> Result<(), String> {
        let Some(host) = &self.mcp.host else {
            return Ok(());
        };
        let level = self.mcp_level();
        let mut server = host.server.lock().expect("mcp server mutex poisoned");
        if level == McpAccessLevel::Off {
            *server = None;
        } else if server.is_none() {
            let _runtime = self.rt.enter();
            let started =
                IpcServer::start(&host.data_dir, host.secret.clone(), host.handlers.clone())
                    .map_err(|e| format!("Could not open the MCP socket: {e}"))?;
            *server = Some(started);
        }
        Ok(())
    }

    fn mcp_level(&self) -> McpAccessLevel {
        self.store.load_mcp_config().unwrap_or_default().level
    }

    pub fn set_mcp_level(&self, level: McpAccessLevel) -> Result<(), String> {
        // Saved from another window, the change would not reach the socket.
        if self.mcp.host.is_none() {
            return Err(self.mcp.unavailable.unwrap_or(UNAVAILABLE).to_owned());
        }
        self.store
            .save_mcp_config(&McpConfig { level })
            .map_err(|_| "Could not save the MCP setting".to_owned())?;
        if level == McpAccessLevel::ReadDraftAndSend {
            self.authorize_reply_notifications();
        }
        self.apply_mcp_level()
    }

    pub fn mcp_status(&self) -> McpStatus {
        McpStatus {
            level: self.mcp_level(),
            unavailable: self.mcp.unavailable,
            listening: self
                .mcp
                .host
                .as_ref()
                .is_some_and(|host| host.server.lock().is_ok_and(|server| server.is_some())),
        }
    }

    /// The configuration to paste into an MCP client. The app never edits one.
    /// Only the window that serves MCP knows which database a client would reach.
    pub fn mcp_client_config(&self) -> Option<String> {
        self.mcp.client_config()
    }
}

impl McpState {
    fn client_config(&self) -> Option<String> {
        self.host
            .as_ref()
            .map(|_| client_config(&sidecar_path(), self.custom_dir.as_deref()))
    }
}

/// Where the packaged app keeps the sidecar.
pub fn sidecar_path() -> PathBuf {
    let exe = std::env::current_exe().unwrap_or_default();
    sidecar_for(&exe, std::env::consts::OS)
}

/// Next to the executable, except in a macOS bundle where it is in `Helpers`.
fn sidecar_for(exe: &Path, os: &str) -> PathBuf {
    let dir = exe.parent().unwrap_or(Path::new(""));
    match os {
        "macos" => dir
            .parent()
            .unwrap_or(dir)
            .join("Helpers")
            .join("outlook-mcp"),
        "windows" => dir.join("outlook-mcp.exe"),
        _ => dir.join("outlook-mcp"),
    }
}

fn client_config(sidecar: &Path, data_dir: Option<&Path>) -> String {
    let mut server = serde_json::json!({ "command": sidecar.to_string_lossy() });
    if let Some(dir) = data_dir {
        server["args"] = serde_json::json!(["--data-dir", dir.to_string_lossy()]);
    }
    let config = serde_json::json!({ "mcpServers": { "outlook-desktop": server } });
    serde_json::to_string_pretty(&config).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn client_config_names_the_data_dir_only_when_it_is_not_the_default() {
        let plain = client_config(Path::new("/A B/outlook-mcp"), None);
        let value: serde_json::Value = serde_json::from_str(&plain).unwrap();
        let server = &value["mcpServers"]["outlook-desktop"];
        assert_eq!(server["command"], "/A B/outlook-mcp");
        assert!(server.get("args").is_none());
        let custom = client_config(Path::new("x"), Some(Path::new("/tmp/d")));
        assert!(custom.contains("--data-dir") && custom.contains("/tmp/d"));
    }

    #[test]
    fn the_sidecar_is_looked_for_where_each_package_puts_it() {
        let mac = Path::new("/X.app/Contents/MacOS/outlook-desktop");
        assert_eq!(
            sidecar_for(mac, "macos"),
            Path::new("/X.app/Contents/Helpers/outlook-mcp")
        );
        let windows = Path::new("/Apps/Outlook Desktop/outlook-desktop.exe");
        assert_eq!(
            sidecar_for(windows, "windows"),
            Path::new("/Apps/Outlook Desktop/outlook-mcp.exe")
        );
    }

    #[test]
    fn windows_paths_are_escaped_in_the_client_config() {
        let sidecar = r"C:\Users\Nguyễn Văn A\new tools\outlook-mcp.exe";
        let data = r"D:\mail data\test";
        let config = client_config(Path::new(sidecar), Some(Path::new(data)));
        assert!(config.contains(r"C:\\Users\\"));
        let value: serde_json::Value = serde_json::from_str(&config).unwrap();
        let server = &value["mcpServers"]["outlook-desktop"];
        assert_eq!(server["command"], sidecar);
        assert_eq!(server["args"], serde_json::json!(["--data-dir", data]));
    }

    #[test]
    fn a_window_that_does_not_serve_offers_no_client_config() {
        let secondary = McpState {
            custom_dir: Some(PathBuf::from("/tmp/d")),
            unavailable: Some(OTHER_WINDOW),
            host: None,
        };
        assert!(secondary.client_config().is_none());
    }

    #[test]
    fn one_window_per_directory_serves_mcp() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(claim_endpoint(dir.path(), false).unwrap_err(), OTHER_WINDOW);
        let first = claim_endpoint(dir.path(), true).unwrap();
        assert_eq!(claim_endpoint(dir.path(), true).unwrap_err(), FOLDER_TAKEN);
        drop(first);
        assert!(claim_endpoint(dir.path(), true).is_ok());
    }
}
