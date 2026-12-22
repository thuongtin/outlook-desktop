//! The condition tree being edited, and the readable form of a stored rule.
//!
//! `NOT` is a flag on a group or condition. Every operation keeps the tree inside the
//! limits of `outlook_core::rules`, so the editor can simply disable what does not fit.

use outlook_core::rules::{MAX_DEPTH, MAX_NODES, RuleField, RuleNode, RuleOp};

#[derive(Debug, Clone)]
pub enum Node<V> {
    Group {
        negated: bool,
        /// `ANY` when true, `ALL` otherwise.
        any: bool,
        children: Vec<Node<V>>,
    },
    Condition {
        negated: bool,
        field: RuleField,
        op: RuleOp,
        value: V,
    },
}

impl<V> Node<V> {
    /// Builds the editable tree. The root is always a group.
    pub fn from_rule(rule: &RuleNode, value: &mut impl FnMut(&str) -> V) -> Self {
        let node = Self::convert(rule, false, value);
        match node {
            Node::Group { .. } => node,
            condition => Node::Group {
                negated: false,
                any: false,
                children: vec![condition],
            },
        }
    }

    fn convert(rule: &RuleNode, negated: bool, value: &mut impl FnMut(&str) -> V) -> Self {
        match rule {
            RuleNode::Not { child } => Self::convert(child, !negated, value),
            RuleNode::All { children } | RuleNode::Any { children } => Node::Group {
                negated,
                any: matches!(rule, RuleNode::Any { .. }),
                children: children
                    .iter()
                    .map(|child| Self::convert(child, false, value))
                    .collect(),
            },
            RuleNode::Condition {
                field,
                op,
                value: text,
            } => Node::Condition {
                negated,
                field: *field,
                op: *op,
                value: value(text),
            },
        }
    }

    pub fn to_rule(&self, text: &impl Fn(&V) -> String) -> RuleNode {
        let node = match self {
            Node::Group { any, children, .. } => {
                let children = children.iter().map(|c| c.to_rule(text)).collect();
                if *any {
                    RuleNode::Any { children }
                } else {
                    RuleNode::All { children }
                }
            }
            Node::Condition {
                field, op, value, ..
            } => RuleNode::Condition {
                field: *field,
                op: *op,
                value: text(value),
            },
        };
        if self.negated() {
            RuleNode::Not {
                child: Box::new(node),
            }
        } else {
            node
        }
    }

    pub fn negated(&self) -> bool {
        match self {
            Node::Group { negated, .. } | Node::Condition { negated, .. } => *negated,
        }
    }

    /// Stored nodes in this subtree; a `NOT` counts as one.
    pub fn count(&self) -> usize {
        let own = 1 + usize::from(self.negated());
        match self {
            Node::Group { children, .. } => own + children.iter().map(Self::count).sum::<usize>(),
            Node::Condition { .. } => own,
        }
    }

    /// Stored levels in this subtree; a `NOT` takes one.
    pub fn height(&self) -> usize {
        let own = 1 + usize::from(self.negated());
        match self {
            Node::Group { children, .. } => {
                own + children.iter().map(Self::height).max().unwrap_or(0)
            }
            Node::Condition { .. } => own,
        }
    }

    pub fn get(&self, path: &[usize]) -> Option<&Self> {
        match path.split_first() {
            None => Some(self),
            Some((index, rest)) => match self {
                Node::Group { children, .. } => children.get(*index)?.get(rest),
                Node::Condition { .. } => None,
            },
        }
    }

    pub fn get_mut(&mut self, path: &[usize]) -> Option<&mut Self> {
        match path.split_first() {
            None => Some(self),
            Some((index, rest)) => match self {
                Node::Group { children, .. } => children.get_mut(*index)?.get_mut(rest),
                Node::Condition { .. } => None,
            },
        }
    }

    /// Level of the outermost stored node at `path`; the root starts at 1.
    fn level(&self, path: &[usize]) -> usize {
        let mut level = 1;
        let mut node = self;
        for index in path {
            level += 1 + usize::from(node.negated());
            let Some(child) = node.get(&[*index]) else {
                break;
            };
            node = child;
        }
        level
    }

    /// Room for `levels` more below the group at `path`, and `nodes` more overall.
    fn fits_below(&self, path: &[usize], levels: usize, nodes: usize) -> bool {
        let Some(Node::Group { negated, .. }) = self.get(path) else {
            return false;
        };
        let deepest = self.level(path) + usize::from(*negated) + levels;
        deepest <= MAX_DEPTH && self.count() + nodes <= MAX_NODES
    }

    pub fn can_add_condition(&self, path: &[usize]) -> bool {
        self.fits_below(path, 1, 1)
    }

    /// A new group comes with one condition, so it needs two levels and two nodes.
    pub fn can_add_group(&self, path: &[usize]) -> bool {
        self.fits_below(path, 2, 2)
    }

    pub fn can_toggle_not(&self, path: &[usize]) -> bool {
        let Some(node) = self.get(path) else {
            return false;
        };
        node.negated()
            || (self.level(path) + node.height() <= MAX_DEPTH && self.count() < MAX_NODES)
    }

    pub fn add_condition(&mut self, path: &[usize], value: V) -> bool {
        if !self.can_add_condition(path) {
            return false;
        }
        self.push(path, Self::blank(value))
    }

    pub fn add_group(&mut self, path: &[usize], value: V) -> bool {
        if !self.can_add_group(path) {
            return false;
        }
        let group = Node::Group {
            negated: false,
            any: true,
            children: vec![Self::blank(value)],
        };
        self.push(path, group)
    }

    fn blank(value: V) -> Self {
        Node::Condition {
            negated: false,
            field: RuleField::Subject,
            op: RuleOp::Contains,
            value,
        }
    }

    fn push(&mut self, path: &[usize], child: Self) -> bool {
        match self.get_mut(path) {
            Some(Node::Group { children, .. }) => {
                children.push(child);
                true
            }
            _ => false,
        }
    }

    pub fn toggle_not(&mut self, path: &[usize]) -> bool {
        if !self.can_toggle_not(path) {
            return false;
        }
        match self.get_mut(path) {
            Some(Node::Group { negated, .. } | Node::Condition { negated, .. }) => {
                *negated = !*negated;
                true
            }
            None => false,
        }
    }

    /// The root cannot be removed.
    pub fn remove(&mut self, path: &[usize]) -> bool {
        let Some((index, parent)) = path.split_last() else {
            return false;
        };
        match self.get_mut(parent) {
            Some(Node::Group { children, .. }) if *index < children.len() => {
                children.remove(*index);
                true
            }
            _ => false,
        }
    }

    pub fn can_move(&self, path: &[usize], down: bool) -> bool {
        let Some((index, parent)) = path.split_last() else {
            return false;
        };
        match self.get(parent) {
            Some(Node::Group { children, .. }) if down => index + 1 < children.len(),
            Some(Node::Group { .. }) => *index > 0,
            _ => false,
        }
    }

    pub fn move_sibling(&mut self, path: &[usize], down: bool) -> bool {
        if !self.can_move(path, down) {
            return false;
        }
        let Some((index, parent)) = path.split_last() else {
            return false;
        };
        let other = if down { index + 1 } else { index - 1 };
        match self.get_mut(parent) {
            Some(Node::Group { children, .. }) => {
                children.swap(*index, other);
                true
            }
            _ => false,
        }
    }
}

pub const FIELDS: [RuleField; 6] = [
    RuleField::Subject,
    RuleField::FromAddress,
    RuleField::FromDomain,
    RuleField::Recipient,
    RuleField::Account,
    RuleField::Body,
];

const OPS: [RuleOp; 9] = [
    RuleOp::Contains,
    RuleOp::NotContains,
    RuleOp::ContainsWord,
    RuleOp::Equals,
    RuleOp::NotEquals,
    RuleOp::StartsWith,
    RuleOp::EndsWith,
    RuleOp::DomainIs,
    RuleOp::Regex,
];

/// Operators offered for a field: `domain is` only makes sense for addresses.
pub fn ops_for(field: RuleField) -> impl Iterator<Item = RuleOp> {
    let text_only = matches!(field, RuleField::Subject | RuleField::Body);
    OPS.into_iter()
        .filter(move |op| !(text_only && *op == RuleOp::DomainIs))
}

pub fn field_label(field: RuleField) -> &'static str {
    match field {
        RuleField::Subject => "subject",
        RuleField::FromAddress => "from address",
        RuleField::FromDomain => "from domain",
        RuleField::Recipient => "recipient",
        RuleField::Account => "account",
        RuleField::Body => "body",
    }
}

pub fn op_label(op: RuleOp) -> &'static str {
    match op {
        RuleOp::Contains => "contains",
        RuleOp::NotContains => "does not contain",
        RuleOp::ContainsWord => "contains the word",
        RuleOp::Equals => "equals",
        RuleOp::NotEquals => "does not equal",
        RuleOp::StartsWith => "starts with",
        RuleOp::EndsWith => "ends with",
        RuleOp::DomainIs => "is",
        RuleOp::Regex => "matches regex",
    }
}

fn condition_text(field: RuleField, op: RuleOp, value: &str) -> String {
    let (field, op_text) = (field_label(field), op_label(op));
    if op == RuleOp::DomainIs {
        format!("{field} {op_text} {value}")
    } else {
        format!("{field} {op_text} \"{value}\"")
    }
}

/// The rule as one sentence, e.g. `(from domain is ebay.com) AND (subject contains "sold")`.
pub fn sentence(node: &RuleNode) -> String {
    match node {
        RuleNode::All { children } => join(children, " AND "),
        RuleNode::Any { children } => join(children, " OR "),
        RuleNode::Not { child } => format!("NOT ({})", sentence(child)),
        RuleNode::Condition { field, op, value } => condition_text(*field, *op, value),
    }
}

fn join(children: &[RuleNode], separator: &str) -> String {
    if let [only] = children {
        return sentence(only);
    }
    children
        .iter()
        .map(|child| match child {
            RuleNode::Not { .. } => sentence(child),
            _ => format!("({})", sentence(child)),
        })
        .collect::<Vec<_>>()
        .join(separator)
}

/// One line per condition, in the order `CompiledRule::explain` reports them.
pub fn condition_labels(node: &RuleNode) -> Vec<String> {
    fn walk(node: &RuleNode, negated: bool, out: &mut Vec<String>) {
        match node {
            RuleNode::All { children } | RuleNode::Any { children } => {
                children.iter().for_each(|c| walk(c, negated, out));
            }
            RuleNode::Not { child } => walk(child, !negated, out),
            RuleNode::Condition { field, op, value } => {
                let text = condition_text(*field, *op, value);
                out.push(if negated {
                    format!("{text} (inside NOT)")
                } else {
                    text
                });
            }
        }
    }
    let mut out = Vec::new();
    walk(node, false, &mut out);
    out
}

#[cfg(test)]
mod tests {
    use outlook_core::rules::{RULE_VERSION, RuleDefinition, RuleError, compile};
    use proptest::prelude::*;

    use super::*;

    type Tree = Node<String>;

    fn root() -> Tree {
        Node::Group {
            negated: false,
            any: false,
            children: vec![Node::blank("sold".into())],
        }
    }

    fn compiles(tree: &Tree) -> Result<(), RuleError> {
        compile(&RuleDefinition {
            version: RULE_VERSION,
            root: tree.to_rule(&String::clone),
        })
        .map(|_| ())
    }

    fn paths(node: &Tree, prefix: &mut Vec<usize>, out: &mut Vec<Vec<usize>>) {
        out.push(prefix.clone());
        if let Node::Group { children, .. } = node {
            for (index, child) in children.iter().enumerate() {
                prefix.push(index);
                paths(child, prefix, out);
                prefix.pop();
            }
        }
    }

    #[test]
    fn readable_sentence_matches_the_plan_example() {
        let cond = |field, op, value: &str| RuleNode::Condition {
            field,
            op,
            value: value.into(),
        };
        let rule = RuleNode::All {
            children: vec![
                cond(RuleField::FromDomain, RuleOp::DomainIs, "ebay.com"),
                cond(RuleField::Subject, RuleOp::Contains, "sold"),
                RuleNode::Not {
                    child: Box::new(cond(RuleField::Subject, RuleOp::Contains, "unsold")),
                },
            ],
        };
        assert_eq!(
            sentence(&rule),
            "(from domain is ebay.com) AND (subject contains \"sold\") AND \
             NOT (subject contains \"unsold\")"
        );
        assert_eq!(
            condition_labels(&rule)[2],
            "subject contains \"unsold\" (inside NOT)"
        );
        let tree = Node::from_rule(&rule, &mut |v| v.to_owned());
        assert_eq!(tree.to_rule(&String::clone), rule);
    }

    #[test]
    fn depth_limit_disables_further_nesting() {
        let mut tree = root();
        let mut path = Vec::new();
        while tree.add_group(&path, "x".into()) {
            let Some(Node::Group { children, .. }) = tree.get(&path) else {
                panic!("group expected");
            };
            path.push(children.len() - 1);
        }
        assert_eq!(tree.height(), MAX_DEPTH);
        assert!(!tree.can_add_group(&path));
        assert!(!tree.can_toggle_not(&path));
        assert_eq!(compiles(&tree), Ok(()));
    }

    #[test]
    fn node_limit_disables_adding() {
        let mut tree = root();
        while tree.add_condition(&[], "x".into()) {}
        assert_eq!(tree.count(), MAX_NODES);
        assert!(!tree.can_add_group(&[]));
        assert!(!tree.can_toggle_not(&[0]));
        assert_eq!(compiles(&tree), Ok(()));
    }

    proptest! {
        #[test]
        fn no_sequence_of_edits_exceeds_a_limit(
            steps in prop::collection::vec((0u8..6, any::<prop::sample::Index>()), 0..250)
        ) {
            let mut tree = root();
            for (action, pick) in steps {
                let mut all = Vec::new();
                paths(&tree, &mut Vec::new(), &mut all);
                let path = all[pick.index(all.len())].clone();
                match action {
                    0 => { tree.add_condition(&path, "v".into()); }
                    1 => { tree.add_group(&path, "v".into()); }
                    2 => { tree.toggle_not(&path); }
                    3 => { tree.remove(&path); }
                    4 => { tree.move_sibling(&path, false); }
                    _ => { tree.move_sibling(&path, true); }
                }
                prop_assert!(tree.height() <= MAX_DEPTH);
                prop_assert!(tree.count() <= MAX_NODES);
                // The only way to an invalid rule is a group left without conditions.
                prop_assert!(matches!(compiles(&tree), Ok(()) | Err(RuleError::EmptyGroup)));
                let stored = tree.to_rule(&String::clone);
                let again = Node::from_rule(&stored, &mut |v| v.to_owned());
                prop_assert_eq!(again.to_rule(&String::clone), stored);
            }
        }
    }
}
