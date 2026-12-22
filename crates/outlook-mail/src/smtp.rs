//! SMTP submission with XOAUTH2. The transport is written here, not taken from a
//! library, because the outcome depends on the exact stage a failure happens in:
//! only a failure after the end-of-DATA marker started is `Unknown`.

use std::future::Future;
use std::io;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use outlook_core::{OutgoingState, ReplyRequest, SecretString, SendFailure, SendOutcome};
use rustls::pki_types::ServerName;
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;
use tokio_rustls::TlsConnector;

use crate::imap::encode_xoauth2;
use crate::reply_mime::{build_reply_mime, mail_address};
use crate::sender::{DraftIdSink, MailSender};

pub const DEFAULT_SMTP_HOST: &str = "smtp-mail.outlook.com";
pub const DEFAULT_SMTP_PORT: u16 = 587;

const IO_TIMEOUT: Duration = Duration::from_secs(30);
const DATA_REPLY_TIMEOUT: Duration = Duration::from_secs(120);
const MAX_REPLY_LINE: u64 = 4 * 1024;
const MAX_REPLY_LINES: usize = 100;

#[derive(Clone)]
pub struct SmtpSender {
    host: String,
    port: u16,
    tls: Arc<rustls::ClientConfig>,
}

impl SmtpSender {
    pub fn new(host: impl Into<String>, port: u16) -> Result<Self, String> {
        let mut roots = rustls::RootCertStore::empty();
        for cert in rustls_native_certs::load_native_certs().certs {
            let _ = roots.add(cert);
        }
        let tls = rustls::ClientConfig::builder_with_provider(Arc::new(
            rustls::crypto::aws_lc_rs::default_provider(),
        ))
        .with_safe_default_protocol_versions()
        .map_err(|e| format!("TLS init failed: {e}"))?
        .with_root_certificates(roots)
        .with_no_client_auth();
        Ok(Self {
            host: host.into(),
            port,
            tls: Arc::new(tls),
        })
    }

    pub fn production() -> Result<Self, String> {
        Self::new(DEFAULT_SMTP_HOST, DEFAULT_SMTP_PORT)
    }
}

#[async_trait]
impl MailSender for SmtpSender {
    async fn send_reply(
        &self,
        token: &SecretString,
        req: &ReplyRequest,
        _sink: &dyn DraftIdSink,
    ) -> SendOutcome {
        let envelope = match Envelope::from_request(req) {
            Ok(envelope) => envelope,
            Err(failure) => return SendOutcome::Failed(failure),
        };
        let tcp = match tokio::time::timeout(
            IO_TIMEOUT,
            TcpStream::connect((self.host.as_str(), self.port)),
        )
        .await
        {
            Ok(Ok(tcp)) => tcp,
            _ => return not_sent("connect"),
        };
        let Ok(server_name) = ServerName::try_from(self.host.clone()) else {
            return not_sent("tls");
        };
        let connector = TlsConnector::from(self.tls.clone());
        let upgrade = |tcp: TcpStream| async move { connector.connect(server_name, tcp).await };
        submit(tcp, upgrade, &req.from, token, &envelope).await
    }

    async fn check_unknown(
        &self,
        _token: &SecretString,
        _req: &ReplyRequest,
    ) -> Option<OutgoingState> {
        None
    }
}

struct Envelope {
    from: String,
    recipients: Vec<String>,
    data: Vec<u8>,
}

impl Envelope {
    fn from_request(req: &ReplyRequest) -> Result<Self, SendFailure> {
        let data = build_reply_mime(req)?;
        let from = mail_address(&req.from)?.to_string();
        let recipients = req
            .to
            .iter()
            .chain(&req.cc)
            .map(|a| mail_address(&a.address).map(|a| a.to_string()))
            .collect::<Result<Vec<_>, _>>()?;
        Ok(Self {
            from,
            recipients,
            data,
        })
    }
}

fn not_sent(code: &str) -> SendOutcome {
    SendOutcome::Failed(SendFailure::NotSent { code: code.into() })
}

fn rejected(code: u16) -> SendOutcome {
    SendOutcome::Failed(SendFailure::Rejected {
        code: format!("smtp_{code}"),
    })
}

struct Reply {
    code: u16,
    text: String,
}

struct Connection<S> {
    stream: BufReader<S>,
}

impl<S: AsyncRead + AsyncWrite + Unpin + Send> Connection<S> {
    fn new(stream: S) -> Self {
        Self {
            stream: BufReader::new(stream),
        }
    }

    async fn write(&mut self, bytes: &[u8]) -> io::Result<()> {
        tokio::time::timeout(IO_TIMEOUT, async {
            let inner = self.stream.get_mut();
            inner.write_all(bytes).await?;
            inner.flush().await
        })
        .await
        .map_err(|_| io::Error::from(io::ErrorKind::TimedOut))?
    }

    async fn read_reply(&mut self, timeout: Duration) -> io::Result<Reply> {
        tokio::time::timeout(timeout, async {
            let mut text = String::new();
            for _ in 0..MAX_REPLY_LINES {
                let mut line = Vec::new();
                (&mut self.stream)
                    .take(MAX_REPLY_LINE)
                    .read_until(b'\n', &mut line)
                    .await?;
                if !line.ends_with(b"\n") {
                    return Err(io::Error::from(io::ErrorKind::UnexpectedEof));
                }
                let line = String::from_utf8_lossy(&line);
                let line = line.trim_end();
                let code = line
                    .get(..3)
                    .and_then(|c| c.parse::<u16>().ok())
                    .ok_or_else(|| io::Error::from(io::ErrorKind::InvalidData))?;
                text.push_str(line.get(4..).unwrap_or_default());
                text.push('\n');
                if line.as_bytes().get(3) != Some(&b'-') {
                    return Ok(Reply { code, text });
                }
            }
            Err(io::Error::from(io::ErrorKind::InvalidData))
        })
        .await
        .map_err(|_| io::Error::from(io::ErrorKind::TimedOut))?
    }

    async fn command(&mut self, line: &str) -> io::Result<Reply> {
        self.write(format!("{line}\r\n").as_bytes()).await?;
        self.read_reply(IO_TIMEOUT).await
    }
}

/// Runs one submission over a plain stream that `upgrade` turns into TLS.
async fn submit<S, T, U, Fut>(
    plain: S,
    upgrade: U,
    user: &str,
    token: &SecretString,
    envelope: &Envelope,
) -> SendOutcome
where
    S: AsyncRead + AsyncWrite + Unpin + Send,
    T: AsyncRead + AsyncWrite + Unpin + Send,
    U: FnOnce(S) -> Fut + Send,
    Fut: Future<Output = io::Result<T>> + Send,
{
    match prepare(plain, upgrade, user, token, envelope).await {
        Ok(conn) => finish(conn).await,
        Err(outcome) => outcome,
    }
}

/// Everything up to, but not including, the end-of-DATA marker. No failure here
/// can leave the message delivered.
async fn prepare<S, T, U, Fut>(
    plain: S,
    upgrade: U,
    user: &str,
    token: &SecretString,
    envelope: &Envelope,
) -> Result<Connection<T>, SendOutcome>
where
    S: AsyncRead + AsyncWrite + Unpin + Send,
    T: AsyncRead + AsyncWrite + Unpin + Send,
    U: FnOnce(S) -> Fut + Send,
    Fut: Future<Output = io::Result<T>> + Send,
{
    let io_failed = |_: io::Error| not_sent("smtp_io");
    let ehlo = "EHLO [127.0.0.1]";

    let mut conn = Connection::new(plain);
    expect(conn.read_reply(IO_TIMEOUT).await.map_err(io_failed)?, 220)?;
    let hello = expect(conn.command(ehlo).await.map_err(io_failed)?, 250)?;
    let offers_tls = hello
        .text
        .lines()
        .any(|l| l.trim().eq_ignore_ascii_case("STARTTLS"));
    if !offers_tls {
        return Err(not_sent("starttls_missing"));
    }
    expect(conn.command("STARTTLS").await.map_err(io_failed)?, 220)?;
    // Bytes buffered before the handshake would be injected plaintext.
    if !conn.stream.buffer().is_empty() {
        return Err(not_sent("tls"));
    }
    let secure = tokio::time::timeout(IO_TIMEOUT, upgrade(conn.stream.into_inner()))
        .await
        .map_err(|_| not_sent("tls"))?
        .map_err(|_| not_sent("tls"))?;

    let mut conn = Connection::new(secure);
    expect(conn.command(ehlo).await.map_err(io_failed)?, 250)?;
    authenticate(&mut conn, user, token).await?;

    let mail = format!("MAIL FROM:<{}>", envelope.from);
    expect(conn.command(&mail).await.map_err(io_failed)?, 250)?;
    for recipient in &envelope.recipients {
        let line = format!("RCPT TO:<{recipient}>");
        let reply = conn.command(&line).await.map_err(io_failed)?;
        if !matches!(reply.code, 250 | 251) {
            // No partial delivery: abandon the whole transaction.
            let _ = conn.command("RSET").await;
            return Err(SendOutcome::Failed(SendFailure::Rejected {
                code: "recipient_rejected".into(),
            }));
        }
    }
    expect(conn.command("DATA").await.map_err(io_failed)?, 354)?;
    conn.write(&dot_stuffed(&envelope.data))
        .await
        .map_err(io_failed)?;
    Ok(conn)
}

async fn finish<T: AsyncRead + AsyncWrite + Unpin + Send>(mut conn: Connection<T>) -> SendOutcome {
    let unknown = |code: &str| SendOutcome::Unknown { code: code.into() };
    if conn.write(b"\r\n.\r\n").await.is_err() {
        return unknown("smtp_data_write");
    }
    let Ok(reply) = conn.read_reply(DATA_REPLY_TIMEOUT).await else {
        return unknown("smtp_data_reply");
    };
    let outcome = match reply.code {
        250 => SendOutcome::Accepted,
        400..=599 => rejected(reply.code),
        _ => unknown("smtp_data_reply"),
    };
    // The outcome is already decided; a failing QUIT changes nothing.
    let _ = conn.command("QUIT").await;
    outcome
}

async fn authenticate<T: AsyncRead + AsyncWrite + Unpin + Send>(
    conn: &mut Connection<T>,
    user: &str,
    token: &SecretString,
) -> Result<(), SendOutcome> {
    let line = format!("AUTH XOAUTH2 {}", encode_xoauth2(user, token));
    let mut reply = conn.command(&line).await.map_err(|_| not_sent("smtp_io"))?;
    if reply.code == 334 {
        // An empty response makes the server return the final status.
        reply = conn.command("").await.map_err(|_| not_sent("smtp_io"))?;
    }
    if reply.code == 235 {
        return Ok(());
    }
    let disabled = reply.text.contains("SmtpClientAuthentication is disabled");
    Err(SendOutcome::Failed(if disabled {
        SendFailure::SmtpDisabled
    } else if matches!(reply.code, 530 | 535) {
        SendFailure::Unauthorized
    } else {
        SendFailure::NotSent {
            code: format!("smtp_{}", reply.code),
        }
    }))
}

fn expect(reply: Reply, code: u16) -> Result<Reply, SendOutcome> {
    if reply.code == code {
        Ok(reply)
    } else {
        Err(rejected(reply.code))
    }
}

/// Doubles leading dots and drops the final line break, which the end marker adds back.
fn dot_stuffed(data: &[u8]) -> Vec<u8> {
    let data = data.strip_suffix(b"\r\n").unwrap_or(data);
    let mut out = Vec::with_capacity(data.len() + 16);
    let mut line_start = true;
    for &byte in data {
        if line_start && byte == b'.' {
            out.push(b'.');
        }
        out.push(byte);
        line_start = byte == b'\n';
    }
    out
}

#[cfg(test)]
#[path = "smtp_tests.rs"]
mod tests;
