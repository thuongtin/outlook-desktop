//! Notification rules: a nested AND/OR/NOT condition tree over one message.
//!
//! Pure logic only. Storage lives in `outlook-store`, execution in `outlook-scheduler`.

mod eval;
mod model;
mod templates;

#[cfg(test)]
mod tests;

pub use eval::{CompiledRule, ConditionResult, compile};
pub use model::{
    MAX_BODY_BYTES, MAX_DEPTH, MAX_JSON_BYTES, MAX_NODES, MAX_REGEX_CHARS, MAX_VALUE_CHARS,
    RULE_VERSION, RuleDefinition, RuleError, RuleField, RuleInput, RuleNode, RuleOp, Truth,
};
pub use templates::{RuleTemplate, TemplateSenders, templates};

use sha2::{Digest, Sha256};

/// Identity of a message for "notify once": stable across resyncs, protocol switches and
/// account re-adds. Uses the Message-ID when there is one.
pub fn message_key(
    internet_message_id: &str,
    sender_email: &str,
    subject: &str,
    received_at_ms: i64,
) -> String {
    let id = internet_message_id.trim();
    let id = id.strip_prefix('<').unwrap_or(id);
    let id = id.strip_suffix('>').unwrap_or(id).trim();
    if !id.is_empty() {
        return format!("mid:{id}");
    }
    let mut hash = Sha256::new();
    hash.update(sender_email.trim().to_lowercase());
    hash.update([0]);
    hash.update(subject.trim());
    hash.update([0]);
    hash.update(received_at_ms.div_euclid(1000).to_be_bytes());
    let hex: String = hash.finalize().iter().map(|b| format!("{b:02x}")).collect();
    format!("fp:{hex}")
}
