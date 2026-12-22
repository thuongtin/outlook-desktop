//! Starting points for common marketplace events. The phrases and domains are estimates
//! for the user to edit: marketplaces change their subjects without notice.

use super::model::{RULE_VERSION, RuleDefinition, RuleField, RuleNode, RuleOp};

#[derive(Debug, Clone)]
pub struct RuleTemplate {
    pub key: &'static str,
    pub name: &'static str,
    pub definition: RuleDefinition,
}

/// Which senders a template accepts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TemplateSenders {
    /// Only the domains in `MARKETPLACE_DOMAINS`.
    Marketplaces,
    /// Any sender, for marketplaces that are not listed.
    Anyone,
}

/// Sender domains shared by every template. Add a marketplace by adding its domain.
///
/// `tiktok.com` also covers subdomains such as `shop.tiktok.com`. It comes from TikTok's
/// own anti-phishing pages, which name `@tiktok.com` and `@shop.tiktok.com` as official:
/// <https://seller-th.tiktok.com/university/essay?knowledge_id=8252620058855185&lang=en>,
/// <https://ads.tiktok.com/help/article/how-to-avoid-phishing-attempts?lang=en>.
/// Neither page lists the senders of US seller notifications, so it is unverified there.
const MARKETPLACE_DOMAINS: &[&str] = &[
    "ebay.com",
    "ebay.co.uk",
    "ebay.de",
    "etsy.com",
    "amazon.com",
    "paypal.com",
    "tiktok.com",
];

type Phrase = (RuleOp, &'static str);

const fn has(value: &'static str) -> Phrase {
    (RuleOp::Contains, value)
}

const fn word(value: &'static str) -> Phrase {
    (RuleOp::ContainsWord, value)
}

const CASE_OPENED: &[Phrase] = &[
    has("opened a case"),
    has("case opened"),
    has("return request"),
    has("refund request"),
    has("item not received"),
    has("opened a dispute"),
    has("chargeback"),
    has("a-to-z"),
];
const CASE_EXCLUDED: &[Phrase] = &[has("case closed"), has("case resolved")];

const BUYER_MESSAGE: &[Phrase] = &[
    has("sent a message"),
    has("new message"),
    has("question about"),
    has("message from"),
];
const BUYER_EXCLUDED: &[Phrase] = &[has("newsletter"), has("message center update")];

const SALE: &[Phrase] = &[
    word("sold"),
    has("made the sale"),
    has("made a sale"),
    has("sold ship now"),
    has("new order"),
];
const SALE_EXCLUDED: &[Phrase] = &[
    has("unsold"),
    has("not sold"),
    has("didn't sell"),
    has("didn\u{2019}t sell"),
    has("recently sold"),
    has("your order is confirmed"),
];

fn subjects(phrases: &[Phrase]) -> RuleNode {
    RuleNode::Any {
        children: phrases
            .iter()
            .map(|(op, value)| RuleNode::Condition {
                field: RuleField::Subject,
                op: *op,
                value: (*value).into(),
            })
            .collect(),
    }
}

fn template(
    key: &'static str,
    name: &'static str,
    wanted: &[Phrase],
    excluded: &[Phrase],
    senders: TemplateSenders,
) -> RuleTemplate {
    let domains = RuleNode::Any {
        children: MARKETPLACE_DOMAINS
            .iter()
            .map(|domain| RuleNode::Condition {
                field: RuleField::FromDomain,
                op: RuleOp::DomainIs,
                value: (*domain).into(),
            })
            .collect(),
    };
    let mut children = vec![
        subjects(wanted),
        RuleNode::Not {
            child: Box::new(subjects(excluded)),
        },
    ];
    if senders == TemplateSenders::Marketplaces {
        children.insert(0, domains);
    }
    let root = RuleNode::All { children };
    RuleTemplate {
        key,
        name,
        definition: RuleDefinition {
            version: RULE_VERSION,
            root,
        },
    }
}

pub fn templates(senders: TemplateSenders) -> Vec<RuleTemplate> {
    [
        ("case_opened", "Case opened", CASE_OPENED, CASE_EXCLUDED),
        (
            "buyer_message",
            "Buyer message",
            BUYER_MESSAGE,
            BUYER_EXCLUDED,
        ),
        ("sale", "Sale", SALE, SALE_EXCLUDED),
    ]
    .into_iter()
    .map(|(key, name, wanted, excluded)| template(key, name, wanted, excluded, senders))
    .collect()
}
