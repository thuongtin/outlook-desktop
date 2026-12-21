pub mod backend;
pub mod graph;
pub mod imap;
pub mod mime;

pub use backend::{MAX_RAW_MIME_BYTES, MailBackend, MailError, RemoteFolder, RemoteMessageMeta};
pub use graph::{DEFAULT_GRAPH_BASE, GraphBackend};
pub use imap::{DEFAULT_IMAP_HOST, DEFAULT_IMAP_PORT, ImapBackend, encode_xoauth2};
pub use mime::{ParsedMimeMessage, extract_attachment_bytes, parse_raw_mime, sanitize_email_html};
