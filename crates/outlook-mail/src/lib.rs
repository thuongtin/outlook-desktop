pub mod backend;
pub mod graph;
pub mod graph_send;
pub mod imap;
pub mod mime;
pub mod reply_headers;
pub mod reply_mime;
pub mod sender;
pub mod smtp;

pub use backend::{
    MAX_RAW_MIME_BYTES, MailBackend, MailError, MessageCursor, MessagePage, RemoteFolder,
    RemoteMessageMeta,
};
pub use graph::{DEFAULT_GRAPH_BASE, GraphBackend};
pub use graph_send::GraphSender;
pub use imap::{DEFAULT_IMAP_HOST, DEFAULT_IMAP_PORT, ImapBackend, encode_xoauth2};
pub use mime::{ParsedMimeMessage, extract_attachment_bytes, parse_raw_mime, sanitize_email_html};
pub use reply_headers::{
    RAW_HEADERS_LIMIT, headers_truncated, parse_reply_headers, reply_threading,
};
pub use reply_mime::build_reply_mime;
pub use sender::{DraftIdSink, MailSender};
pub use smtp::{DEFAULT_SMTP_HOST, DEFAULT_SMTP_PORT, SmtpSender};
