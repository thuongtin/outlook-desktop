use std::borrow::Cow;
use std::collections::HashSet;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use ammonia::Builder;
use mail_parser::MessageParser;
use outlook_core::{AttachmentMeta, EmailAddress, detect_otp};
use sha2::{Digest, Sha256};

#[derive(Debug, Clone)]
pub struct ParsedMimeMessage {
    pub to: Vec<EmailAddress>,
    pub cc: Vec<EmailAddress>,
    pub body_text: Option<String>,
    pub body_html_sanitized: Option<String>,
    pub raw_headers: String,
    pub attachments: Vec<AttachmentMeta>,
    pub has_blocked_remote_images: bool,
    pub sha256_hex: String,
    pub otp_code: Option<String>,
}

/// Sanitizes untrusted email HTML using `ammonia`, stripping scripts, forms, iframes,
/// event handlers, and `javascript:` URLs. Remote `<img>` URLs are filtered after HTML
/// attribute decoding so entity-encoded schemes cannot bypass default image blocking.
pub fn sanitize_email_html(raw_html: &str, allow_remote_images: bool) -> (String, bool) {
    let blocked_remote = Arc::new(AtomicBool::new(false));

    let mut allowed_schemes = HashSet::new();
    allowed_schemes.insert("https");
    allowed_schemes.insert("http");
    allowed_schemes.insert("mailto");

    let mut builder = Builder::default();
    builder.url_schemes(allowed_schemes);
    builder.rm_tags([
        "script", "style", "iframe", "form", "input", "object", "embed", "base",
    ]);
    if !allow_remote_images {
        let blocked_flag = blocked_remote.clone();
        builder.attribute_filter(move |element, attribute, value| {
            if element == "img" && (attribute == "src" || attribute == "srcset") {
                let normalized = value
                    .chars()
                    .filter(|c| !c.is_control() && !c.is_whitespace())
                    .collect::<String>()
                    .to_ascii_lowercase();
                if normalized.starts_with("http://")
                    || normalized.starts_with("https://")
                    || normalized.starts_with("//")
                    || (attribute == "srcset"
                        && (normalized.contains("http://")
                            || normalized.contains("https://")
                            || normalized.contains("//")))
                {
                    blocked_flag.store(true, Ordering::Relaxed);
                    return None;
                }
            }
            Some(Cow::Borrowed(value))
        });
    }
    let clean = builder.clean(raw_html).to_string();
    (clean, blocked_remote.load(Ordering::Relaxed))
}

pub fn parse_raw_mime(raw: &[u8], allow_remote_images: bool) -> ParsedMimeMessage {
    let sha256_hex = hex_encode(&Sha256::digest(raw));
    let raw_headers = extract_raw_headers(raw);

    let Some(msg) = MessageParser::default().parse(raw) else {
        let fallback_text = String::from_utf8_lossy(raw).into_owned();
        return ParsedMimeMessage {
            to: vec![],
            cc: vec![],
            body_text: Some(fallback_text),
            body_html_sanitized: None,
            raw_headers,
            attachments: vec![],
            has_blocked_remote_images: false,
            sha256_hex,
            otp_code: None,
        };
    };

    let to = msg
        .to()
        .map(|addrs| {
            addrs
                .mailboxes()
                .filter_map(|a| {
                    Some(EmailAddress {
                        name: a.name().unwrap_or("").to_owned(),
                        address: a.address()?.to_ascii_lowercase(),
                    })
                })
                .collect()
        })
        .unwrap_or_default();

    let cc = msg
        .cc()
        .map(|addrs| {
            addrs
                .mailboxes()
                .filter_map(|a| {
                    Some(EmailAddress {
                        name: a.name().unwrap_or("").to_owned(),
                        address: a.address()?.to_ascii_lowercase(),
                    })
                })
                .collect()
        })
        .unwrap_or_default();

    let body_text = msg.body_text(0).map(|cow| cow.into_owned());
    let (body_html_sanitized, has_blocked_remote_images) = match msg.body_html(0) {
        Some(html) => {
            let (clean, blocked) = sanitize_email_html(&html, allow_remote_images);
            (Some(clean), blocked)
        }
        None => (None, false),
    };

    let attachments = msg
        .attachments()
        .enumerate()
        .map(|(index, part)| AttachmentMeta {
            index,
            filename: sanitize_filename(part.attachment_name().unwrap_or("attachment.bin")),
            content_type: part
                .content_type()
                .map(|ct| {
                    if let Some(sub) = ct.subtype() {
                        format!("{}/{sub}", ct.ctype())
                    } else {
                        ct.ctype().to_owned()
                    }
                })
                .unwrap_or_else(|| "application/octet-stream".into()),
            size_bytes: part.decoded_len(),
        })
        .collect();

    let subject = msg.subject().unwrap_or("");
    let otp_body = body_text
        .as_deref()
        .or(body_html_sanitized.as_deref())
        .unwrap_or("");
    let otp_code = detect_otp(subject, otp_body).code;

    ParsedMimeMessage {
        to,
        cc,
        body_text,
        body_html_sanitized,
        raw_headers,
        attachments,
        has_blocked_remote_images,
        sha256_hex,
        otp_code,
    }
}

pub fn extract_attachment_bytes(raw: &[u8], index: usize) -> Option<(String, Vec<u8>)> {
    let msg = MessageParser::default().parse(raw)?;
    let part = msg.attachments().nth(index)?;
    let name = sanitize_filename(part.attachment_name().unwrap_or("attachment.bin"));
    Some((name, part.decoded().into_owned()))
}

fn sanitize_filename(name: &str) -> String {
    let base = name
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or("attachment.bin")
        .trim();
    let cleaned: String = base
        .chars()
        .filter(|c| !c.is_control() && !matches!(c, '/' | '\\' | '\0'))
        .take(180)
        .collect();
    if cleaned.is_empty() || cleaned == "." || cleaned == ".." {
        "attachment.bin".into()
    } else {
        cleaned
    }
}

fn extract_raw_headers(raw: &[u8]) -> String {
    let split = raw
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .or_else(|| raw.windows(2).position(|w| w == b"\n\n"))
        .unwrap_or(raw.len().min(16 * 1024));
    String::from_utf8_lossy(&raw[..split.min(16 * 1024)]).into_owned()
}

fn hex_encode(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        use std::fmt::Write;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn html_sanitizer_strips_scripts_handlers_and_blocks_remote_images() {
        let dirty = r#"<div><script>alert(1)</script><a href="javascript:evil()">bad</a><img src="https://tracker.example/p.png" onerror="x()"><img src="&#104;ttps://entity.example/pixel.gif"><p>Hello</p></div>"#;
        let (clean, blocked) = sanitize_email_html(dirty, false);
        assert!(blocked);
        assert!(!clean.contains("<script"));
        assert!(!clean.contains("javascript:"));
        assert!(!clean.contains("onerror"));
        assert!(!clean.contains("tracker.example"));
        assert!(!clean.contains("entity.example"));
        assert!(clean.contains("Hello"));

        let (allowed_clean, allowed_blocked) = sanitize_email_html(dirty, true);
        assert!(!allowed_blocked);
        assert!(allowed_clean.contains("entity.example"));
    }

    #[test]
    fn parses_multipart_mime_with_otp_and_attachment() {
        let raw = concat!(
            "From: Security <sec@example.com>\r\n",
            "To: Alice <alice@outlook.com>\r\n",
            "Subject: Your verification code\r\n",
            "MIME-Version: 1.0\r\n",
            "Content-Type: multipart/mixed; boundary=\"B1\"\r\n\r\n",
            "--B1\r\n",
            "Content-Type: text/plain; charset=utf-8\r\n\r\n",
            "Use verification code 654321 now.\r\n",
            "--B1\r\n",
            "Content-Type: application/pdf\r\n",
            "Content-Disposition: attachment; filename=\"../evil/report.pdf\"\r\n\r\n",
            "%PDF-1.4 sample\r\n",
            "--B1--\r\n"
        );
        let parsed = parse_raw_mime(raw.as_bytes(), false);
        assert_eq!(parsed.otp_code.as_deref(), Some("654321"));
        assert_eq!(parsed.attachments.len(), 1);
        assert_eq!(parsed.attachments[0].filename, "report.pdf");
    }
}
