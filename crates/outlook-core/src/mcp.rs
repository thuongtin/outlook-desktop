//! What the user allows MCP clients to do.

use serde::{Deserialize, Serialize};

/// Ordered: each level includes the ones before it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum McpAccessLevel {
    /// No socket is opened.
    #[default]
    Off,
    Read,
    ReadAndDraft,
    ReadDraftAndSend,
}
