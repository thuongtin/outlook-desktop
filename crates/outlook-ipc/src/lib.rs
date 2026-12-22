//! Local IPC between the app and the `outlook-mcp` sidecar.
//!
//! One JSON line each way per connection, over a Unix socket or a Windows named
//! pipe that only the current user can reach. No network port is opened.

mod auth;
mod handlers;
mod protocol;
mod replies;
mod server;
#[cfg(unix)]
mod transport_unix;
#[cfg(windows)]
mod transport_windows;

pub use auth::ENDPOINT_FILE;
pub use handlers::{BodyLoader, Handlers};
pub use protocol::{IpcError, IpcRequest, IpcResponse, MAX_REQUEST_BYTES, MAX_RESPONSE_BYTES};
pub use replies::ReplyActions;
pub use server::{IpcServer, ServerSecret};
