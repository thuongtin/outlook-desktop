//! Stored rule types, limits and errors.

use std::fmt;

use serde::{Deserialize, Serialize};

pub const RULE_VERSION: u32 = 1;
pub const MAX_DEPTH: usize = 5;
pub const MAX_NODES: usize = 100;
pub const MAX_VALUE_CHARS: usize = 500;
pub const MAX_REGEX_CHARS: usize = 300;
pub const MAX_JSON_BYTES: usize = 64 * 1024;
/// Only the first part of a body is matched.
pub const MAX_BODY_BYTES: usize = 256 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuleDefinition {
    pub version: u32,
    pub root: RuleNode,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum RuleNode {
    All {
        children: Vec<RuleNode>,
    },
    Any {
        children: Vec<RuleNode>,
    },
    Not {
        child: Box<RuleNode>,
    },
    Condition {
        field: RuleField,
        op: RuleOp,
        value: String,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RuleField {
    Subject,
    FromAddress,
    FromDomain,
    Recipient,
    Account,
    Body,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RuleOp {
    Contains,
    NotContains,
    ContainsWord,
    Equals,
    NotEquals,
    StartsWith,
    EndsWith,
    DomainIs,
    Regex,
}

/// Three-valued logic: `Unknown` means the body is needed and not available.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Truth {
    True,
    False,
    Unknown,
}

#[derive(Debug, Clone, Copy)]
pub struct RuleInput<'a> {
    pub subject: &'a str,
    pub from: &'a str,
    /// To and Cc addresses.
    pub recipients: &'a [String],
    /// Address of the receiving account.
    pub account: &'a str,
    /// `None` while the full body has not been downloaded.
    pub body: Option<&'a str>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RuleError {
    InvalidJson,
    TooLarge,
    UnknownVersion(u32),
    TooDeep,
    TooManyNodes,
    EmptyGroup,
    EmptyValue,
    ValueTooLong,
    RegexTooLong,
    InvalidRegex(String),
    DomainNeedsAddress,
}

impl fmt::Display for RuleError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidJson => write!(f, "The rule could not be read"),
            Self::TooLarge => write!(f, "The rule is larger than 64 KB"),
            Self::UnknownVersion(v) => {
                write!(f, "The rule uses version {v}, which this app cannot run")
            }
            Self::TooDeep => write!(f, "Groups can be nested at most {MAX_DEPTH} levels"),
            Self::TooManyNodes => write!(f, "A rule can hold at most {MAX_NODES} items"),
            Self::EmptyGroup => write!(f, "A group has no conditions"),
            Self::EmptyValue => write!(f, "A condition has no value"),
            Self::ValueTooLong => {
                write!(f, "A value is longer than {MAX_VALUE_CHARS} characters")
            }
            Self::RegexTooLong => {
                write!(f, "A regex is longer than {MAX_REGEX_CHARS} characters")
            }
            Self::InvalidRegex(msg) => write!(f, "Invalid regex: {msg}"),
            Self::DomainNeedsAddress => {
                write!(f, "\"domain is\" only applies to address fields")
            }
        }
    }
}

impl std::error::Error for RuleError {}

impl RuleDefinition {
    /// Parses stored JSON, refusing oversized input before looking at it.
    pub fn from_json(json: &str) -> Result<Self, RuleError> {
        if json.len() > MAX_JSON_BYTES {
            return Err(RuleError::TooLarge);
        }
        serde_json::from_str(json).map_err(|_| RuleError::InvalidJson)
    }

    pub fn to_json(&self) -> Result<String, RuleError> {
        let json = serde_json::to_string(self).map_err(|_| RuleError::InvalidJson)?;
        if json.len() > MAX_JSON_BYTES {
            return Err(RuleError::TooLarge);
        }
        Ok(json)
    }
}
