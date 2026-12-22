//! Accept loop and per-connection limits.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use tokio::io::{
    AsyncBufReadExt as _, AsyncRead, AsyncReadExt as _, AsyncWrite, AsyncWriteExt as _, BufReader,
};
use tokio::sync::Semaphore;
use tokio::task::{JoinHandle, JoinSet};
use tracing::warn;

use crate::auth::{self, tokens_match};
use crate::handlers::Handlers;
use crate::protocol::{
    IpcError, IpcRequest, IpcResponse, MAX_REQUEST_BYTES, MAX_RESPONSE_BYTES, PROTOCOL_VERSION,
};
#[cfg(unix)]
use crate::transport_unix as transport;
#[cfg(windows)]
use crate::transport_windows as transport;

const DEADLINE: Duration = Duration::from_secs(30);
const MAX_CONNECTIONS: usize = 8;

/// Generated once per app launch and shared by every server of that launch.
#[derive(Clone)]
pub struct ServerSecret(Arc<str>);

impl ServerSecret {
    pub fn generate() -> io::Result<Self> {
        Ok(Self(auth::random_hex::<32>()?.into()))
    }
}

/// A listening server. Dropping it closes the socket, ends open connections and
/// removes the endpoint file.
pub struct IpcServer {
    task: JoinHandle<()>,
    data_dir: PathBuf,
}

impl IpcServer {
    /// Must be called inside a Tokio runtime, and only by the process holding the
    /// instance lock of `data_dir`: it replaces any socket left there.
    pub fn start(data_dir: &Path, secret: ServerSecret, handlers: Handlers) -> io::Result<Self> {
        let mut listener = transport::Listener::bind(data_dir)?;
        auth::write_endpoint(data_dir, listener.address(), &secret.0)?;
        let task = tokio::spawn(async move {
            let limit = Arc::new(Semaphore::new(MAX_CONNECTIONS));
            let mut connections = JoinSet::new();
            loop {
                while connections.try_join_next().is_some() {}
                let Ok(permit) = limit.clone().acquire_owned().await else {
                    return;
                };
                match listener.accept().await {
                    Ok(stream) => {
                        let (secret, handlers) = (secret.clone(), handlers.clone());
                        connections.spawn(async move {
                            serve(stream, &secret, &handlers).await;
                            drop(permit);
                        });
                    }
                    Err(err) => {
                        warn!(kind = ?err.kind(), "mcp ipc accept failed");
                        tokio::time::sleep(Duration::from_millis(200)).await;
                    }
                }
            }
        });
        Ok(Self {
            task,
            data_dir: data_dir.to_owned(),
        })
    }

    /// Removes what an earlier run may have left behind. Same precondition as `start`.
    pub fn clean_up(data_dir: &Path) {
        auth::remove_endpoint(data_dir);
        transport::remove_stale(data_dir);
    }
}

impl Drop for IpcServer {
    fn drop(&mut self) {
        self.task.abort();
        Self::clean_up(&self.data_dir);
    }
}

/// Answers one request and closes. The whole exchange shares one deadline.
async fn serve<S>(stream: S, secret: &ServerSecret, handlers: &Handlers)
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let deadline = tokio::time::Instant::now() + DEADLINE;
    let (reader, mut writer) = tokio::io::split(stream);
    let mut reader = BufReader::new(reader.take(MAX_REQUEST_BYTES as u64 + 1));
    let mut line = Vec::new();
    match tokio::time::timeout_at(deadline, reader.read_until(b'\n', &mut line)).await {
        Ok(Ok(0)) | Ok(Err(_)) | Err(_) => return,
        Ok(Ok(_)) => {}
    }
    let response = respond(&line, secret, handlers, deadline).await;
    let mut out = encode(response);
    out.push(b'\n');
    let _ = tokio::time::timeout_at(deadline, async {
        writer.write_all(&out).await?;
        writer.shutdown().await
    })
    .await;
    // An oversized request may still be arriving: take it, so that closing does
    // not reset the connection before the client has read the answer.
    let mut rest = reader.into_inner().into_inner();
    let _ = tokio::time::timeout(
        Duration::from_millis(500),
        tokio::io::copy(&mut rest, &mut tokio::io::sink()),
    )
    .await;
}

async fn respond(
    line: &[u8],
    secret: &ServerSecret,
    handlers: &Handlers,
    deadline: tokio::time::Instant,
) -> IpcResponse {
    let fail = |id: String, error| IpcResponse {
        id,
        result: None,
        error: Some(error),
    };
    if line.len() > MAX_REQUEST_BYTES {
        return fail(String::new(), IpcError::request_too_large());
    }
    let Ok(request) = serde_json::from_slice::<IpcRequest>(line) else {
        return fail(String::new(), IpcError::bad_request());
    };
    if !tokens_match(&secret.0, &request.token) {
        return fail(String::new(), IpcError::unauthorized());
    }
    if request.v != PROTOCOL_VERSION {
        return fail(request.id, IpcError::bad_request());
    }
    let call = handlers.call(&request.method, request.params);
    match tokio::time::timeout_at(deadline, call).await {
        Ok(Ok(result)) => IpcResponse {
            id: request.id,
            result: Some(result),
            error: None,
        },
        Ok(Err(error)) => fail(request.id, error),
        Err(_) => fail(request.id, IpcError::timeout()),
    }
}

fn encode(response: IpcResponse) -> Vec<u8> {
    let id = response.id.clone();
    let bytes = serde_json::to_vec(&response).unwrap_or_default();
    if !bytes.is_empty() && bytes.len() < MAX_RESPONSE_BYTES {
        return bytes;
    }
    serde_json::to_vec(&IpcResponse {
        id,
        result: None,
        error: Some(IpcError::response_too_large()),
    })
    .unwrap_or_default()
}

#[cfg(all(test, unix))]
#[path = "server_tests.rs"]
mod tests;

#[cfg(all(test, unix))]
#[path = "reply_server_tests.rs"]
mod reply_tests;
