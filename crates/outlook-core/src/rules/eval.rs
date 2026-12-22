//! Compiles a rule once, then evaluates it against messages.

use std::borrow::Cow;

use regex::{Regex, RegexBuilder};
use unicode_normalization::UnicodeNormalization;

use super::model::{
    MAX_BODY_BYTES, MAX_DEPTH, MAX_NODES, MAX_REGEX_CHARS, MAX_VALUE_CHARS, RULE_VERSION,
    RuleDefinition, RuleError, RuleField, RuleInput, RuleNode, RuleOp, Truth,
};
use crate::otp::search_key;

const REGEX_SIZE_LIMIT: usize = 1024 * 1024;

#[derive(Debug)]
enum Node {
    All(Vec<Node>),
    Any(Vec<Node>),
    Not(Box<Node>),
    Condition {
        field: RuleField,
        op: RuleOp,
        matcher: Matcher,
    },
}

#[derive(Debug)]
enum Matcher {
    /// Folded value: case, diacritics and `đ` are ignored.
    Text(String),
    /// Lowercase domain without a leading `@`.
    Domain(String),
    /// Runs on the original NFC text: case-insensitive, diacritic-sensitive.
    Pattern(Regex),
}

#[derive(Debug)]
pub struct CompiledRule {
    root: Node,
}

/// Outcome of one condition, in the order conditions appear in the tree.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ConditionResult {
    pub field: RuleField,
    pub op: RuleOp,
    pub truth: Truth,
}

/// Validates a definition against every limit and prepares it for evaluation.
pub fn compile(def: &RuleDefinition) -> Result<CompiledRule, RuleError> {
    if def.version != RULE_VERSION {
        return Err(RuleError::UnknownVersion(def.version));
    }
    let mut nodes = 0;
    let root = compile_node(&def.root, 1, &mut nodes)?;
    def.to_json()?;
    Ok(CompiledRule { root })
}

fn compile_node(node: &RuleNode, depth: usize, nodes: &mut usize) -> Result<Node, RuleError> {
    if depth > MAX_DEPTH {
        return Err(RuleError::TooDeep);
    }
    *nodes += 1;
    if *nodes > MAX_NODES {
        return Err(RuleError::TooManyNodes);
    }
    let mut group = |children: &[RuleNode]| -> Result<Vec<Node>, RuleError> {
        if children.is_empty() {
            return Err(RuleError::EmptyGroup);
        }
        children
            .iter()
            .map(|c| compile_node(c, depth + 1, nodes))
            .collect()
    };
    Ok(match node {
        RuleNode::All { children } => Node::All(group(children)?),
        RuleNode::Any { children } => Node::Any(group(children)?),
        RuleNode::Not { child } => Node::Not(Box::new(compile_node(child, depth + 1, nodes)?)),
        RuleNode::Condition { field, op, value } => Node::Condition {
            field: *field,
            op: *op,
            matcher: compile_matcher(*field, *op, value)?,
        },
    })
}

fn compile_matcher(field: RuleField, op: RuleOp, value: &str) -> Result<Matcher, RuleError> {
    let chars = value.chars().count();
    if chars > MAX_VALUE_CHARS {
        return Err(RuleError::ValueTooLong);
    }
    if value.trim().is_empty() {
        return Err(RuleError::EmptyValue);
    }
    match op {
        RuleOp::Regex => {
            if chars > MAX_REGEX_CHARS {
                return Err(RuleError::RegexTooLong);
            }
            let pattern: String = value.nfc().collect();
            RegexBuilder::new(&pattern)
                .case_insensitive(true)
                .size_limit(REGEX_SIZE_LIMIT)
                .build()
                .map(Matcher::Pattern)
                .map_err(|e| RuleError::InvalidRegex(e.to_string()))
        }
        RuleOp::DomainIs => {
            if matches!(field, RuleField::Subject | RuleField::Body) {
                return Err(RuleError::DomainNeedsAddress);
            }
            let domain = value.trim().trim_start_matches('@').to_lowercase();
            if domain.is_empty() {
                return Err(RuleError::EmptyValue);
            }
            Ok(Matcher::Domain(domain))
        }
        _ => {
            let key = search_key(&[value]);
            if key.is_empty() {
                return Err(RuleError::EmptyValue);
            }
            Ok(Matcher::Text(key))
        }
    }
}

/// Text of each field, prepared once per message.
struct Fields<'a> {
    subject: Prepared<'a>,
    from: Prepared<'a>,
    from_domain: Prepared<'a>,
    recipients: Vec<Prepared<'a>>,
    account: Prepared<'a>,
    body: Option<Prepared<'a>>,
}

struct Prepared<'a> {
    raw: Cow<'a, str>,
    key: String,
}

impl<'a> Prepared<'a> {
    fn new(text: &'a str) -> Self {
        Self {
            raw: Cow::Owned(text.nfc().collect()),
            key: search_key(&[text]),
        }
    }
}

fn domain_of(address: &str) -> &str {
    let address = address.trim().trim_end_matches(['>', '.']);
    address.rsplit_once('@').map_or(address, |(_, d)| d)
}

fn capped_body(body: &str) -> &str {
    if body.len() <= MAX_BODY_BYTES {
        return body;
    }
    let mut end = MAX_BODY_BYTES;
    while !body.is_char_boundary(end) {
        end -= 1;
    }
    &body[..end]
}

impl<'a> Fields<'a> {
    fn new(input: &RuleInput<'a>) -> Self {
        Self {
            subject: Prepared::new(input.subject),
            from: Prepared::new(input.from),
            from_domain: Prepared::new(domain_of(input.from)),
            recipients: input.recipients.iter().map(|r| Prepared::new(r)).collect(),
            account: Prepared::new(input.account),
            body: input.body.map(|b| Prepared::new(capped_body(b))),
        }
    }
}

fn contains_word(haystack: &str, needle: &str) -> bool {
    let mut from = 0;
    while let Some(found) = haystack[from..].find(needle) {
        let start = from + found;
        let end = start + needle.len();
        let before = haystack[..start].chars().next_back();
        let after = haystack[end..].chars().next();
        if !before.is_some_and(char::is_alphanumeric) && !after.is_some_and(char::is_alphanumeric) {
            return true;
        }
        from = start + haystack[start..].chars().next().map_or(1, char::len_utf8);
    }
    false
}

/// The positive form of an operator: the negative ones are its negation.
fn positive(op: RuleOp, matcher: &Matcher, text: &Prepared<'_>) -> bool {
    match matcher {
        Matcher::Pattern(re) => re.is_match(&text.raw),
        Matcher::Domain(domain) => {
            let actual = domain_of(&text.raw).to_lowercase();
            actual
                .strip_suffix(domain.as_str())
                .is_some_and(|head| head.is_empty() || head.ends_with('.'))
        }
        Matcher::Text(value) => match op {
            RuleOp::ContainsWord => contains_word(&text.key, value),
            RuleOp::Equals | RuleOp::NotEquals => text.key == *value,
            RuleOp::StartsWith => text.key.starts_with(value.as_str()),
            RuleOp::EndsWith => text.key.ends_with(value.as_str()),
            _ => text.key.contains(value.as_str()),
        },
    }
}

fn condition(field: RuleField, op: RuleOp, matcher: &Matcher, fields: &Fields<'_>) -> Truth {
    let found = match field {
        RuleField::Subject => positive(op, matcher, &fields.subject),
        RuleField::FromAddress => positive(op, matcher, &fields.from),
        RuleField::FromDomain => positive(op, matcher, &fields.from_domain),
        RuleField::Account => positive(op, matcher, &fields.account),
        RuleField::Recipient => fields.recipients.iter().any(|r| positive(op, matcher, r)),
        RuleField::Body => match &fields.body {
            Some(body) => positive(op, matcher, body),
            None => return Truth::Unknown,
        },
    };
    let negated = matches!(op, RuleOp::NotContains | RuleOp::NotEquals);
    if found != negated {
        Truth::True
    } else {
        Truth::False
    }
}

fn eval_node(node: &Node, fields: &Fields<'_>) -> Truth {
    match node {
        Node::All(children) => combine(children, fields, Truth::False),
        Node::Any(children) => combine(children, fields, Truth::True),
        Node::Not(child) => match eval_node(child, fields) {
            Truth::True => Truth::False,
            Truth::False => Truth::True,
            Truth::Unknown => Truth::Unknown,
        },
        Node::Condition { field, op, matcher } => condition(*field, *op, matcher, fields),
    }
}

/// `decisive` is False for ALL and True for ANY.
fn combine(children: &[Node], fields: &Fields<'_>, decisive: Truth) -> Truth {
    let mut unknown = false;
    for child in children {
        let truth = eval_node(child, fields);
        if truth == decisive {
            return decisive;
        }
        unknown |= truth == Truth::Unknown;
    }
    match (unknown, decisive) {
        (true, _) => Truth::Unknown,
        (false, Truth::False) => Truth::True,
        (false, _) => Truth::False,
    }
}

fn explain_node(node: &Node, fields: &Fields<'_>, out: &mut Vec<ConditionResult>) {
    match node {
        Node::All(children) | Node::Any(children) => {
            for child in children {
                explain_node(child, fields, out);
            }
        }
        Node::Not(child) => explain_node(child, fields, out),
        Node::Condition { field, op, matcher } => out.push(ConditionResult {
            field: *field,
            op: *op,
            truth: condition(*field, *op, matcher, fields),
        }),
    }
}

impl CompiledRule {
    pub fn eval(&self, input: &RuleInput<'_>) -> Truth {
        eval_node(&self.root, &Fields::new(input))
    }

    /// Every condition's own outcome, for the test screen.
    pub fn explain(&self, input: &RuleInput<'_>) -> Vec<ConditionResult> {
        let mut out = Vec::new();
        explain_node(&self.root, &Fields::new(input), &mut out);
        out
    }
}
