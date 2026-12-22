//! Selectable and copyable mail text.
//!
//! Plain bodies and raw headers use a read-only `Textarea`: `TextView::html`
//! collapses whitespace outside `<pre>`, while the textarea keeps the text exactly
//! and supports the native select-all and copy shortcuts. Short header fields use
//! `SelectableText`.

use std::hash::{DefaultHasher, Hash, Hasher};

use gpui_kit::base::SelectableText;
use gpui_kit::component::input::{Textarea, TextareaState};
use gpui_kit::*;
use outlook_core::MessageDetail;

use crate::state::BodyViewMode;

/// Upper bound for auto-grow so the textarea never scrolls on its own.
const MAX_ROWS: usize = 1_000_000;

/// Converts CRLF and lone CR line endings to LF.
pub fn normalize_newlines(text: &str) -> String {
    text.replace("\r\n", "\n").replace('\r', "\n")
}

/// Text placed on the clipboard by "Copy all", or `None` while the full content
/// of the current mode is not loaded. A preview snippet is never a substitute.
pub fn full_copy_text(detail: &MessageDetail, mode: BodyViewMode) -> Option<String> {
    let source = match mode {
        BodyViewMode::Rich | BodyViewMode::Plain => detail.body_text.as_deref(),
        BodyViewMode::Headers => detail.raw_headers.as_deref(),
    };
    source
        .filter(|text| !text.trim().is_empty())
        .map(normalize_newlines)
}

/// A single selectable run for a short field such as the subject or a recipient list.
pub fn selectable_plain(id: impl Into<ElementId>, text: impl Into<SharedString>) -> AnyElement {
    SelectableText::new(id, text)
        .in_paint_order()
        .into_any_element()
}

/// A read-only, auto-sized text block for a body or header dump.
///
/// `id` must identify the message and mode so a selection never carries over to
/// other content; the content hash rebuilds the state when a body finishes loading.
pub fn selectable_document(
    id: &str,
    text: &str,
    text_size: Rems,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let text = normalize_newlines(text);
    let mut hasher = DefaultHasher::new();
    text.hash(&mut hasher);
    let key = SharedString::from(format!("{id}-{:x}", hasher.finish()));
    let state = window.use_keyed_state(key, cx, |window, cx| {
        TextareaState::new(window, cx)
            .auto_grow(1, MAX_ROWS)
            .default_value(text)
    });
    Textarea::new(&state)
        .readonly(true)
        .appearance(false)
        .bordered(false)
        .w_full()
        .px_0()
        .py_0()
        .text_size(text_size)
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use outlook_core::MessageSummary;
    use proptest::prelude::*;

    use super::*;

    fn detail(body_text: Option<&str>, raw_headers: Option<&str>) -> MessageDetail {
        MessageDetail {
            summary: MessageSummary {
                id: 1,
                account_id: 1,
                account_email: "owner@example.com".into(),
                folder_id: 1,
                remote_id: "r1".into(),
                internet_message_id: "<m1@example.com>".into(),
                received_at: 0,
                first_seen_at: 0,
                subject: "Subject".into(),
                sender_name: "Sender".into(),
                sender_email: "sender@example.com".into(),
                snippet: "preview only".into(),
                otp_code: None,
                priority: "normal".into(),
                is_read: true,
                has_attachments: false,
                size_bytes: 0,
                has_cached_body: true,
            },
            to: Vec::new(),
            cc: Vec::new(),
            body_text: body_text.map(str::to_owned),
            body_html_sanitized: None,
            raw_headers: raw_headers.map(str::to_owned),
            attachments: Vec::new(),
            has_blocked_remote_images: false,
        }
    }

    #[::core::prelude::v1::test]
    fn copies_body_in_rich_and_plain_and_headers_in_headers_mode() {
        let d = detail(
            Some("Xin chào\r\n\r\n  <b>a & b</b>\r"),
            Some("From: a\r\nTo: b"),
        );
        let body = Some("Xin chào\n\n  <b>a & b</b>\n".to_owned());
        assert_eq!(full_copy_text(&d, BodyViewMode::Rich), body);
        assert_eq!(full_copy_text(&d, BodyViewMode::Plain), body);
        assert_eq!(
            full_copy_text(&d, BodyViewMode::Headers),
            Some("From: a\nTo: b".to_owned())
        );
    }

    #[::core::prelude::v1::test]
    fn never_copies_the_preview_when_content_is_missing() {
        for missing in [detail(None, None), detail(Some(" \r\n"), Some(""))] {
            for mode in [
                BodyViewMode::Rich,
                BodyViewMode::Plain,
                BodyViewMode::Headers,
            ] {
                assert_eq!(full_copy_text(&missing, mode), None);
            }
        }
    }

    proptest! {
        #[::core::prelude::v1::test]
        fn newline_normalization_keeps_every_line(lines in prop::collection::vec("[^\r\n]*", 1..20), crlf in any::<bool>()) {
            let joined = lines.join(if crlf { "\r\n" } else { "\n" });
            prop_assert_eq!(normalize_newlines(&joined), lines.join("\n"));
        }

        #[::core::prelude::v1::test]
        fn normalized_text_has_no_carriage_return(text in any::<String>()) {
            let once = normalize_newlines(&text);
            prop_assert!(!once.contains('\r'));
            prop_assert_eq!(normalize_newlines(&once), once.clone());
        }
    }
}
