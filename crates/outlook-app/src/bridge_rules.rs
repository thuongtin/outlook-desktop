//! What the rules screen reads and writes. Testing a rule only reads the local store:
//! nothing here queues a check, sends a message or downloads mail.

use outlook_core::import::{ImportParseOptions, parse_import_text};
use outlook_core::rules::{
    CompiledRule, RuleDefinition, RuleInput, TemplateSenders, Truth, compile, templates,
};
use outlook_core::{EmailAddress, MessageSummary};
use outlook_scheduler::scheduler::now_epoch_ms;
use outlook_store::{
    NewStoredMessage, NotifyEntry, NotifyRule, RuleCandidate, RuleFolder, RuleRef, Store,
    UpdateMessageBodyInput, UpsertFolderInput,
};

use super::BackendHandle;
use crate::rule_tree::sentence;

/// How many recent mails a rule is tried on.
pub const TEST_MAILS: usize = 200;
const HISTORY_ROWS: usize = 200;

pub struct RuleRow {
    pub rule: NotifyRule,
    pub summary: String,
    /// Why the rule does not run.
    pub error: Option<String>,
    pub waiting: usize,
    pub failed: usize,
    pub unknown: usize,
}

#[derive(Default)]
pub struct RulesSnapshot {
    pub rows: Vec<RuleRow>,
    pub history: Vec<NotifyEntry>,
    /// Mails that could not be checked after every retry.
    pub failed_checks: usize,
}

/// The only access a rule test has to the database: two reads.
pub trait TestMailSource {
    fn recent(&self, limit: usize) -> Result<Vec<MessageSummary>, String>;
    fn candidate(&self, message_id: i64) -> Result<Option<RuleCandidate>, String>;
}

impl TestMailSource for Store {
    fn recent(&self, limit: usize) -> Result<Vec<MessageSummary>, String> {
        self.list_rule_scope_messages(limit)
            .map_err(|_| "Could not read the local mail".to_owned())
    }

    fn candidate(&self, message_id: i64) -> Result<Option<RuleCandidate>, String> {
        self.rule_candidate(message_id)
            .map_err(|_| "Could not read the local mail".to_owned())
    }
}

pub struct TestRow {
    pub message_id: i64,
    pub account_id: i64,
    pub subject: String,
    pub sender: String,
    pub received_at: i64,
    pub in_junk: bool,
    pub has_body: bool,
    pub truth: Truth,
    /// One per condition, in tree order.
    pub conditions: Vec<Truth>,
}

pub fn run_test(
    source: &impl TestMailSource,
    compiled: &CompiledRule,
) -> Result<Vec<TestRow>, String> {
    let mut rows = Vec::new();
    for mail in source.recent(TEST_MAILS)? {
        let Some(found) = source.candidate(mail.id)? else {
            continue;
        };
        let input = RuleInput {
            subject: &found.subject,
            from: &found.sender_email,
            recipients: &found.recipients,
            account: &found.account_email,
            body: found.body_text.as_deref(),
        };
        rows.push(TestRow {
            message_id: mail.id,
            account_id: mail.account_id,
            truth: compiled.eval(&input),
            conditions: compiled.explain(&input).iter().map(|c| c.truth).collect(),
            has_body: found.body_text.is_some(),
            in_junk: found.folder == RuleFolder::Junk,
            received_at: found.received_at,
            sender: found.sender_email,
            subject: found.subject,
        });
    }
    Ok(rows)
}

fn read_failed<E>(_: E) -> String {
    "Could not read the rules".into()
}

fn write_failed<E>(_: E) -> String {
    "Could not save the rule".into()
}

fn find(store: &Store, id: i64) -> Result<NotifyRule, String> {
    store
        .list_rules()
        .map_err(read_failed)?
        .into_iter()
        .find(|rule| rule.id == id)
        .ok_or_else(|| "This rule no longer exists".into())
}

pub fn read_snapshot(store: &Store) -> RulesSnapshot {
    let history = store.list_notifications(HISTORY_ROWS).unwrap_or_default();
    // Counted over the whole outbox: the history above is only its newest part.
    let open = store.open_alert_counts().unwrap_or_default();
    let count = |id: i64, states: &[&str]| -> usize {
        open.iter()
            .filter(|(rule, state, _)| *rule == id && states.contains(&state.as_str()))
            .map(|(_, _, n)| n)
            .sum()
    };
    let rows = store
        .list_rules()
        .unwrap_or_default()
        .into_iter()
        .map(|rule| {
            let parsed = RuleDefinition::from_json(&rule.definition_json);
            let summary = parsed
                .as_ref()
                .map_or_else(|_| String::new(), |d| sentence(&d.root));
            let error = parsed.and_then(|d| compile(&d).map(drop)).err();
            RuleRow {
                summary,
                error: error.map(|e| e.to_string()),
                waiting: count(rule.id, &["pending", "sending"]),
                failed: count(rule.id, &["failed"]),
                unknown: count(rule.id, &["unknown"]),
                rule,
            }
        })
        .collect();
    RulesSnapshot {
        rows,
        failed_checks: store.failed_rule_checks().unwrap_or_default(),
        history,
    }
}

/// `name`, or `name 2`, `name 3`... so that each rule can be told apart in the history.
fn free_name(store: &Store, name: &str) -> Result<String, String> {
    let taken: Vec<String> = store
        .list_rules()
        .map_err(read_failed)?
        .into_iter()
        .map(|rule| rule.name)
        .collect();
    let mut candidate = name.to_owned();
    let mut n = 2;
    while taken.contains(&candidate) {
        candidate = format!("{name} {n}");
        n += 1;
    }
    Ok(candidate)
}

/// Saves a rule that compiles. A new one starts switched off.
pub fn save_rule(
    store: &Store,
    id: Option<i64>,
    name: &str,
    definition: &RuleDefinition,
    template_key: Option<&str>,
) -> Result<i64, String> {
    let name = name.trim();
    if name.is_empty() {
        return Err("Give the rule a name".into());
    }
    compile(definition).map_err(|e| e.to_string())?;
    let json = definition.to_json().map_err(|e| e.to_string())?;
    let same_name = store
        .list_rules()
        .map_err(read_failed)?
        .into_iter()
        .any(|rule| rule.name == name && Some(rule.id) != id);
    if same_name {
        return Err("Another rule already has this name".into());
    }
    match id {
        Some(id) => {
            if !store
                .update_rule(id, name, &json, now_epoch_ms())
                .map_err(write_failed)?
            {
                return Err("This rule no longer exists".into());
            }
            Ok(id)
        }
        None => store
            .create_rule(name, &json, template_key, now_epoch_ms())
            .map_err(write_failed),
    }
}

/// Switching on needs somewhere to send and a rule that can run.
pub fn set_enabled(
    store: &Store,
    id: i64,
    enabled: bool,
    telegram_configured: bool,
) -> Result<(), String> {
    if enabled {
        if !telegram_configured {
            return Err("Set up Telegram in Settings before switching a rule on".into());
        }
        let rule = find(store, id)?;
        RuleDefinition::from_json(&rule.definition_json)
            .and_then(|d| compile(&d).map(drop))
            .map_err(|e| e.to_string())?;
    }
    store
        .set_rule_enabled(id, enabled, now_epoch_ms())
        .map_err(write_failed)?;
    Ok(())
}

pub fn duplicate_rule(store: &Store, id: i64) -> Result<(), String> {
    let rule = find(store, id)?;
    let name = free_name(store, &format!("{} copy", rule.name))?;
    store
        .create_rule(
            &name,
            &rule.definition_json,
            rule.template_key.as_deref(),
            now_epoch_ms(),
        )
        .map_err(write_failed)?;
    Ok(())
}

pub fn add_template(store: &Store, key: &str, senders: TemplateSenders) -> Result<(), String> {
    let template = templates(senders)
        .into_iter()
        .find(|t| t.key == key)
        .ok_or_else(|| "Unknown template".to_owned())?;
    let name = free_name(store, template.name)?;
    save_rule(store, None, &name, &template.definition, Some(template.key))?;
    Ok(())
}

const DEMO_ACCOUNT: &str = "alex.chen@outlook.com";

/// Fills the rules screen with made-up data for screenshots (`--demo-rules <state>`).
/// `empty` has no rules; `history` also has one alert in each state; `editor`, `regex` and
/// `test` start with a nested rule.
pub fn seed_demo_rules(store: &Store, state: &str) {
    if let Err(error) = seed_demo(store, state) {
        tracing::warn!("could not seed demo rules: {error}");
    }
}

fn seed_demo(store: &Store, state: &str) -> Result<(), String> {
    let now = now_epoch_ms();
    let parsed = parse_import_text(DEMO_ACCOUNT, ImportParseOptions::default());
    store
        .import_accounts(&parsed.accounts, false, now)
        .map_err(write_failed)?;
    let account = store
        .get_account_by_email(DEMO_ACCOUNT)
        .map_err(read_failed)?
        .ok_or("no demo account")?;
    let folder = store
        .upsert_folder(
            &UpsertFolderInput {
                account_id: account.id,
                remote_id: "inbox".into(),
                display_name: "Inbox".into(),
                well_known_role: Some("inbox".into()),
                unread_count: 4,
                total_count: 4,
                imap_uidvalidity: None,
                imap_last_uid: None,
            },
            now,
        )
        .map_err(write_failed)?;

    // (remote id, age in minutes, sender, subject, body)
    let mails = [
        (
            "rule-1",
            8,
            "ebay@ebay.com",
            "Your item sold! Vintage film camera",
            Some("Order number 12-34567-89012. Please ship within 2 days."),
        ),
        (
            "rule-2",
            25,
            "ebay@ebay.com",
            "Case opened: item not received",
            Some("A buyer opened a case. They say: item not received."),
        ),
        (
            "rule-3",
            47,
            "ebay@ebay.com",
            "New message from a buyer about your case",
            None,
        ),
        (
            "rule-4",
            90,
            "news@newsletter.example",
            "Weekly deals for sellers",
            Some("Ten ideas to sell more this week."),
        ),
        (
            "rule-5",
            120,
            "ebay@ebay.com",
            "Your item sold! Mechanical keyboard",
            Some("Order number 98-76543-21098. Please ship within 2 days."),
        ),
    ];
    let mut ids = Vec::new();
    for (remote_id, age, sender, subject, body) in mails {
        let received_at = now - age * 60_000;
        store
            .upsert_message(&NewStoredMessage {
                account_id: account.id,
                folder_id: folder,
                remote_id: remote_id.into(),
                internet_message_id: format!("<{remote_id}@demo.example>"),
                received_at,
                first_seen_at: received_at,
                subject: subject.into(),
                sender_name: String::new(),
                sender_email: sender.into(),
                to_recipients: vec![EmailAddress {
                    name: "Alex Chen".into(),
                    address: DEMO_ACCOUNT.into(),
                }],
                cc_recipients: vec![],
                snippet: subject.into(),
                otp_code: None,
                priority: "normal".into(),
                is_read: false,
                has_attachments: false,
                size_bytes: 2048,
            })
            .map_err(write_failed)?;
        let id = store
            .list_messages(None, None, false, TEST_MAILS)
            .map_err(read_failed)?
            .into_iter()
            .find(|m| m.subject == subject)
            .ok_or("demo mail missing")?
            .id;
        if let Some(body) = body {
            store
                .update_message_body(&UpdateMessageBodyInput {
                    message_id: id,
                    to_recipients: vec![EmailAddress {
                        name: "Alex Chen".into(),
                        address: DEMO_ACCOUNT.into(),
                    }],
                    cc_recipients: vec![],
                    body_text: Some(body.into()),
                    body_html_sanitized: None,
                    raw_headers: None,
                    attachments: vec![],
                    has_blocked_remote_images: false,
                    raw_mime_sha256: String::new(),
                    size_bytes: 2048,
                    otp_code: None,
                })
                .map_err(write_failed)?;
        }
        ids.push(id);
    }

    if state == "empty" {
        return Ok(());
    }
    if matches!(state, "editor" | "regex" | "test") {
        let definition = RuleDefinition::from_json(DEMO_NESTED).map_err(|e| e.to_string())?;
        save_rule(store, None, "Buyer opened a case", &definition, None)?;
    }
    for template in templates(TemplateSenders::Marketplaces) {
        add_template(store, template.key, TemplateSenders::Marketplaces)?;
    }
    if state == "history" {
        seed_demo_history(store, &ids, now)?;
    }
    Ok(())
}

fn seed_demo_history(store: &Store, ids: &[i64], now: i64) -> Result<(), String> {
    let rules = store.list_rules().map_err(read_failed)?;
    // (position in the demo mails, rule that matched it, delivery state)
    let history = [
        (0, "Sale", "sent"),
        (1, "Case opened", "failed"),
        (4, "Sale", "unknown"),
        (2, "Buyer message", "pending"),
    ];
    for (index, (mail, rule_name, state)) in history.into_iter().enumerate() {
        let message_id = *ids.get(mail).ok_or("demo mail missing")?;
        let rule = rules
            .iter()
            .find(|rule| rule.name == rule_name)
            .ok_or("demo rule missing")?;
        store
            .set_rule_enabled(rule.id, true, now)
            .map_err(write_failed)?;
        let enabled_at = find(store, rule.id)?.enabled_at.ok_or("not enabled")?;
        let subject = store
            .rule_candidate(message_id)
            .map_err(read_failed)?
            .ok_or("demo mail missing")?
            .subject;
        let at = now - (history.len() - index) as i64 * 60_000;
        store
            .finish_rule_check(
                message_id,
                Some((
                    "demo-account",
                    &format!("demo-{message_id}"),
                    &[RuleRef {
                        id: rule.id,
                        enabled_at,
                        definition_json: rule.definition_json.clone(),
                    }],
                )),
                |names| {
                    format!(
                        "Rule: {}\nAccount: {DEMO_ACCOUNT}\nFrom: ebay@ebay.com\nSubject: {subject}",
                        names.join(", ")
                    )
                },
                at,
            )
            .map_err(write_failed)?;
        if state == "pending" {
            continue;
        }
        let Some(claimed) = store.claim_notification(now).map_err(write_failed)? else {
            continue;
        };
        match state {
            "sent" => store.notification_sent(claimed.id, 1, at),
            "failed" => store.notification_failed(claimed.id, "telegram_400", at),
            _ => store.notification_unknown(claimed.id, "timeout", at),
        }
        .map_err(write_failed)?;
    }
    Ok(())
}

const DEMO_NESTED: &str = r#"{"version":1,"root":{"type":"all","children":[
{"type":"condition","field":"from_domain","op":"domain_is","value":"ebay.com"},
{"type":"any","children":[
{"type":"condition","field":"subject","op":"contains","value":"case opened"},
{"type":"all","children":[
{"type":"condition","field":"body","op":"contains","value":"item not received"},
{"type":"not","child":{"type":"condition","field":"subject","op":"contains","value":"closed"}}
]}]}]}}"#;

impl BackendHandle {
    pub fn rules_snapshot(&self) -> RulesSnapshot {
        read_snapshot(&self.store)
    }

    pub fn save_rule(
        &self,
        id: Option<i64>,
        name: &str,
        definition: &RuleDefinition,
        template_key: Option<&str>,
    ) -> Result<i64, String> {
        save_rule(&self.store, id, name, definition, template_key)
    }

    pub fn set_rule_enabled(&self, id: i64, enabled: bool) -> Result<(), String> {
        let configured = self.telegram_status().configured();
        set_enabled(&self.store, id, enabled, configured)
    }

    pub fn delete_rule(&self, id: i64) -> Result<(), String> {
        self.store
            .delete_rule(id)
            .map(drop)
            .map_err(|_| "Could not delete the rule".into())
    }

    pub fn duplicate_rule(&self, id: i64) -> Result<(), String> {
        duplicate_rule(&self.store, id)
    }

    pub fn add_rule_template(&self, key: &str, senders: TemplateSenders) -> Result<(), String> {
        add_template(&self.store, key, senders)
    }

    pub fn test_rule(&self, compiled: &CompiledRule) -> Result<Vec<TestRow>, String> {
        run_test(&self.store, compiled)
    }

    pub fn find_rule(&self, id: i64) -> Result<NotifyRule, String> {
        find(&self.store, id)
    }

    pub fn resend_alert(&self, id: i64) -> Result<(), String> {
        match self.store.resend_notification(id, now_epoch_ms()) {
            Ok(true) => Ok(()),
            _ => Err("This alert cannot be sent again".into()),
        }
    }

    pub fn retry_failed_rule_checks(&self) -> Result<(), String> {
        self.store
            .retry_failed_rule_checks()
            .map(drop)
            .map_err(|_| "Could not queue the mails again".into())
    }
}

#[cfg(test)]
#[path = "bridge_rules_tests.rs"]
mod tests;
