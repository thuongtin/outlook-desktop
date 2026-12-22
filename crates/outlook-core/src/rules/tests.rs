use proptest::prelude::*;
use unicode_normalization::UnicodeNormalization;

use super::*;

fn cond(field: RuleField, op: RuleOp, value: &str) -> RuleNode {
    RuleNode::Condition {
        field,
        op,
        value: value.into(),
    }
}

fn def(root: RuleNode) -> RuleDefinition {
    RuleDefinition { version: 1, root }
}

fn not(node: RuleNode) -> RuleNode {
    RuleNode::Not {
        child: Box::new(node),
    }
}

fn eval(root: RuleNode, subject: &str, from: &str, body: Option<&str>) -> Truth {
    let recipients = vec!["me@example.com".to_owned(), "team@shop.test".to_owned()];
    compile(&def(root)).unwrap().eval(&RuleInput {
        subject,
        from,
        recipients: &recipients,
        account: "me@example.com",
        body,
    })
}

#[test]
fn text_ignores_case_and_diacritics_but_regex_keeps_diacritics() {
    let contains = cond(RuleField::Subject, RuleOp::Contains, "da ban");
    assert_eq!(
        eval(contains, "Đơn hàng ĐÃ BÁN", "a@b.c", None),
        Truth::True
    );
    let regex = cond(RuleField::Subject, RuleOp::Regex, "đã bán");
    assert_eq!(eval(regex.clone(), "ĐÃ BÁN", "a@b.c", None), Truth::True);
    assert_eq!(eval(regex, "da ban", "a@b.c", None), Truth::False);
    // A decomposed subject matches a composed pattern.
    let decomposed: String = "Đã bán".nfd().collect();
    let regex = cond(RuleField::Subject, RuleOp::Regex, "^đã");
    assert_eq!(eval(regex, &decomposed, "a@b.c", None), Truth::True);
}

#[test]
fn domain_matches_itself_and_subdomains_only() {
    let rule = cond(RuleField::FromDomain, RuleOp::DomainIs, "@eBay.com");
    for (from, expected) in [
        ("a@ebay.com", Truth::True),
        ("a@X.EBAY.com", Truth::True),
        ("a@notebay.com", Truth::False),
        ("a@ebay.com.evil.test", Truth::False),
    ] {
        assert_eq!(eval(rule.clone(), "", from, None), expected, "{from}");
    }
}

#[test]
fn word_match_needs_boundaries() {
    let rule = cond(RuleField::Subject, RuleOp::ContainsWord, "sold");
    for (subject, expected) in [
        ("Item sold!", Truth::True),
        ("SOLD: camera", Truth::True),
        ("unsold items", Truth::False),
        ("soldier", Truth::False),
        ("unsold, then sold", Truth::True),
    ] {
        assert_eq!(
            eval(rule.clone(), subject, "a@b.c", None),
            expected,
            "{subject}"
        );
    }
}

#[test]
fn negative_recipient_operator_negates_the_whole_match() {
    let has = cond(RuleField::Recipient, RuleOp::Contains, "shop.test");
    let lacks = cond(RuleField::Recipient, RuleOp::NotContains, "shop.test");
    assert_eq!(eval(has, "", "a@b.c", None), Truth::True);
    assert_eq!(eval(lacks, "", "a@b.c", None), Truth::False);
}

#[test]
fn body_conditions_are_unknown_until_loaded_and_capped() {
    let body = cond(RuleField::Body, RuleOp::Contains, "needle");
    assert_eq!(eval(body.clone(), "", "a@b.c", None), Truth::Unknown);
    assert_eq!(eval(not(body.clone()), "", "a@b.c", None), Truth::Unknown);
    let far = format!("{}needle", "é".repeat(MAX_BODY_BYTES));
    assert_eq!(eval(body, "", "a@b.c", Some(&far)), Truth::False);
}

#[test]
fn limits_and_broken_rules_are_rejected() {
    let leaf = || cond(RuleField::Subject, RuleOp::Contains, "x");
    let mut deep = leaf();
    for _ in 1..MAX_DEPTH {
        deep = not(deep);
    }
    assert!(compile(&def(deep.clone())).is_ok());
    assert_eq!(compile(&def(not(deep))).unwrap_err(), RuleError::TooDeep);
    let wide = |n: usize| {
        def(RuleNode::All {
            children: (0..n).map(|_| leaf()).collect(),
        })
    };
    assert!(compile(&wide(MAX_NODES - 1)).is_ok());
    assert_eq!(
        compile(&wide(MAX_NODES)).unwrap_err(),
        RuleError::TooManyNodes
    );
    for (root, expected) in [
        (RuleNode::Any { children: vec![] }, RuleError::EmptyGroup),
        (
            cond(RuleField::Subject, RuleOp::Contains, "  "),
            RuleError::EmptyValue,
        ),
        (
            cond(RuleField::Subject, RuleOp::Contains, &"a".repeat(501)),
            RuleError::ValueTooLong,
        ),
        (
            cond(RuleField::Subject, RuleOp::Regex, &"a".repeat(301)),
            RuleError::RegexTooLong,
        ),
        (
            cond(RuleField::Body, RuleOp::DomainIs, "ebay.com"),
            RuleError::DomainNeedsAddress,
        ),
    ] {
        assert_eq!(compile(&def(root)).unwrap_err(), expected);
    }
    for pattern in ["(", r"\w{100000}"] {
        assert!(matches!(
            compile(&def(cond(RuleField::Subject, RuleOp::Regex, pattern))),
            Err(RuleError::InvalidRegex(_))
        ));
    }
    let mut future = def(leaf());
    future.version = 2;
    assert_eq!(compile(&future).unwrap_err(), RuleError::UnknownVersion(2));
    assert_eq!(
        RuleDefinition::from_json(&" ".repeat(MAX_JSON_BYTES + 1)).unwrap_err(),
        RuleError::TooLarge
    );
    assert_eq!(
        RuleDefinition::from_json("{}").unwrap_err(),
        RuleError::InvalidJson
    );
}

#[test]
fn message_key_uses_message_id_or_a_fingerprint() {
    assert_eq!(message_key(" <Ab@x> ", "s@x", "Hi", 1), "mid:Ab@x");
    assert_eq!(message_key("Ab@x", "other", "other", 9), "mid:Ab@x");
    let fp = message_key("", "S@x", "Hi", 5_000);
    assert!(fp.starts_with("fp:"));
    assert_eq!(fp, message_key("<>", "s@x", " Hi ", 5_999));
    assert_ne!(fp, message_key("", "s@x", "Hi", 6_000));
    assert_ne!(fp, message_key("", "s@x", "Hi!", 5_000));
}

#[test]
fn every_template_compiles_and_separates_match_from_non_match() {
    let cases = [
        (
            "case_opened",
            "A buyer opened a case",
            "Case closed: a buyer opened a case",
        ),
        (
            "buyer_message",
            "Sam sent a message about your item",
            "Newsletter: new message inside",
        ),
        ("sale", "Your item sold!", "Your item didn't sell"),
    ];
    let all = templates(TemplateSenders::Marketplaces);
    assert_eq!(all.len(), cases.len());
    for (template, (key, matching, other)) in all.iter().zip(cases) {
        assert_eq!(template.key, key);
        let compiled = compile(&template.definition).unwrap();
        let run = |subject, from| {
            compiled.eval(&RuleInput {
                subject,
                from,
                recipients: &[],
                account: "me@example.com",
                body: None,
            })
        };
        assert_eq!(
            run(matching, "no-reply@mail.ebay.com"),
            Truth::True,
            "{key}"
        );
        assert_eq!(run(other, "no-reply@ebay.com"), Truth::False, "{key}");
        assert_eq!(run(matching, "no-reply@example.com"), Truth::False, "{key}");
        for from in ["seller@tiktok.com", "no-reply@shop.tiktok.com"] {
            assert_eq!(run(matching, from), Truth::True, "{key} {from}");
        }
        assert_eq!(run(matching, "x@nottiktok.com"), Truth::False, "{key}");
    }
    for (template, (key, matching, other)) in templates(TemplateSenders::Anyone).iter().zip(cases) {
        let compiled = compile(&template.definition).unwrap();
        let run = |subject| {
            compiled.eval(&RuleInput {
                subject,
                from: "no-reply@some-other-market.example",
                recipients: &[],
                account: "me@example.com",
                body: None,
            })
        };
        assert_eq!(run(matching), Truth::True, "{key}");
        assert_eq!(run(other), Truth::False, "{key}");
    }
}

const WORDS: [&str; 5] = ["sold", "case", "Đơn", "unsold", "mua"];
const FIELDS: [RuleField; 6] = [
    RuleField::Subject,
    RuleField::FromAddress,
    RuleField::FromDomain,
    RuleField::Recipient,
    RuleField::Account,
    RuleField::Body,
];
const OPS: [RuleOp; 4] = [
    RuleOp::Contains,
    RuleOp::NotContains,
    RuleOp::Equals,
    RuleOp::NotEquals,
];

fn leaf() -> impl Strategy<Value = RuleNode> {
    (0..FIELDS.len(), 0..OPS.len(), 0..WORDS.len())
        .prop_map(|(f, o, w)| cond(FIELDS[f], OPS[o], WORDS[w]))
}

fn tree() -> impl Strategy<Value = RuleNode> {
    leaf().prop_recursive(3, 24, 3, |inner| {
        prop_oneof![
            prop::collection::vec(inner.clone(), 1..4)
                .prop_map(|children| RuleNode::All { children }),
            prop::collection::vec(inner.clone(), 1..4)
                .prop_map(|children| RuleNode::Any { children }),
            inner.prop_map(not),
        ]
    })
}

#[derive(Debug, Clone)]
struct Mail {
    subject: String,
    from: String,
    recipients: Vec<String>,
    account: String,
    body: String,
}

fn text() -> impl Strategy<Value = String> {
    prop::collection::vec(0..WORDS.len(), 0..3)
        .prop_map(|ids| ids.iter().map(|i| WORDS[*i]).collect::<Vec<_>>().join(" "))
}

fn mail() -> impl Strategy<Value = Mail> {
    (
        text(),
        text(),
        prop::collection::vec(text(), 0..3),
        text(),
        text(),
    )
        .prop_map(|(subject, from, recipients, account, body)| Mail {
            subject,
            from,
            recipients,
            account,
            body,
        })
}

fn run(root: &RuleNode, mail: &Mail, with_body: bool) -> Truth {
    compile(&def(root.clone())).unwrap().eval(&RuleInput {
        subject: &mail.subject,
        from: &mail.from,
        recipients: &mail.recipients,
        account: &mail.account,
        body: with_body.then_some(mail.body.as_str()),
    })
}

/// Independent two-valued evaluator for fully loaded mail.
fn naive(node: &RuleNode, mail: &Mail) -> bool {
    match node {
        RuleNode::All { children } => children.iter().all(|c| naive(c, mail)),
        RuleNode::Any { children } => children.iter().any(|c| naive(c, mail)),
        RuleNode::Not { child } => !naive(child, mail),
        RuleNode::Condition { field, op, value } => {
            let plain = |s: &str| s.to_lowercase().replace('đ', "d").replace('ơ', "o");
            let texts: Vec<&str> = match field {
                RuleField::Subject => vec![&mail.subject],
                RuleField::FromAddress | RuleField::FromDomain => vec![&mail.from],
                RuleField::Recipient => mail.recipients.iter().map(String::as_str).collect(),
                RuleField::Account => vec![&mail.account],
                RuleField::Body => vec![&mail.body],
            };
            let value = plain(value);
            let found = texts.iter().any(|t| match op {
                RuleOp::Equals | RuleOp::NotEquals => plain(t) == value,
                _ => plain(t).contains(&value),
            });
            found != matches!(op, RuleOp::NotContains | RuleOp::NotEquals)
        }
    }
}

fn truth(b: bool) -> Truth {
    if b { Truth::True } else { Truth::False }
}

proptest! {
    #[test]
    fn matches_the_naive_evaluator(root in tree(), mail in mail()) {
        prop_assume!(compile(&def(root.clone())).is_ok());
        let full = run(&root, &mail, true);
        prop_assert_eq!(full, truth(naive(&root, &mail)));
        // Whatever is decided without the body stays true once it is loaded.
        let partial = run(&root, &mail, false);
        if partial != Truth::Unknown {
            prop_assert_eq!(partial, full);
        }
    }

    #[test]
    fn boolean_laws_hold(a in leaf(), b in leaf(), mail in mail(), with_body in any::<bool>()) {
        let eval = |n: &RuleNode| run(n, &mail, with_body);
        prop_assert_eq!(eval(&not(not(a.clone()))), eval(&a));
        let pair = vec![a.clone(), b.clone()];
        let negated = vec![not(a), not(b)];
        prop_assert_eq!(
            eval(&not(RuleNode::All { children: pair.clone() })),
            eval(&RuleNode::Any { children: negated.clone() })
        );
        prop_assert_eq!(
            eval(&not(RuleNode::Any { children: pair })),
            eval(&RuleNode::All { children: negated })
        );
    }

    #[test]
    fn json_round_trips(root in tree()) {
        let definition = def(root);
        let json = definition.to_json().unwrap();
        prop_assert_eq!(RuleDefinition::from_json(&json).unwrap(), definition);
    }

    #[test]
    fn trees_over_the_limits_are_rejected(extra in 0usize..20, deep in any::<bool>()) {
        let mut root = cond(RuleField::Subject, RuleOp::Contains, "x");
        if deep {
            for _ in 0..MAX_DEPTH + extra {
                root = not(root);
            }
            prop_assert_eq!(compile(&def(root)).unwrap_err(), RuleError::TooDeep);
        } else {
            let children = (0..MAX_NODES + extra).map(|_| root.clone()).collect();
            prop_assert_eq!(
                compile(&def(RuleNode::Any { children })).unwrap_err(),
                RuleError::TooManyNodes
            );
        }
    }
}
