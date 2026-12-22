use outlook_store::{InMemoryKeyProvider, VaultCrypto};

use super::*;

fn store() -> Store {
    let provider = InMemoryKeyProvider::from_bytes([9u8; 32]);
    Store::open_in_memory(VaultCrypto::from_provider(&provider).unwrap()).unwrap()
}

fn rows_of(store: &Store) -> usize {
    store.list_notifications(100).unwrap().len()
}

#[test]
fn templates_are_added_switched_off_with_distinct_names() {
    let store = store();
    for template in templates(TemplateSenders::Marketplaces) {
        add_template(&store, template.key, TemplateSenders::Marketplaces).unwrap();
        add_template(&store, template.key, TemplateSenders::Anyone).unwrap();
    }
    let rules = store.list_rules().unwrap();
    assert_eq!(rules.len(), 6);
    assert!(rules.iter().all(|rule| !rule.enabled));
    let mut names: Vec<_> = rules.iter().map(|rule| rule.name.clone()).collect();
    names.sort();
    names.dedup();
    assert_eq!(names.len(), 6);
}

#[test]
fn switching_on_needs_telegram() {
    let store = store();
    add_template(&store, "sale", TemplateSenders::Anyone).unwrap();
    let id = store.list_rules().unwrap()[0].id;
    assert!(set_enabled(&store, id, true, false).is_err());
    assert!(!store.list_rules().unwrap()[0].enabled);
    set_enabled(&store, id, true, true).unwrap();
    assert!(store.list_rules().unwrap()[0].enabled);
    set_enabled(&store, id, false, false).unwrap();
}

#[test]
fn saving_rejects_an_empty_name_a_taken_name_and_a_bad_rule() {
    let store = store();
    let good = templates(TemplateSenders::Anyone).remove(0).definition;
    let id = save_rule(&store, None, "Sales", &good, None).unwrap();
    assert!(save_rule(&store, None, "Sales", &good, None).is_err());
    assert!(save_rule(&store, None, "  ", &good, None).is_err());
    save_rule(&store, Some(id), "Sales", &good, None).unwrap();
    duplicate_rule(&store, id).unwrap();
    duplicate_rule(&store, id).unwrap();
    let names: Vec<_> = store
        .list_rules()
        .unwrap()
        .into_iter()
        .map(|r| r.name)
        .collect();
    assert!(names.contains(&"Sales copy".to_owned()));
    assert!(names.contains(&"Sales copy 2".to_owned()));
}

#[test]
fn testing_a_rule_writes_nothing_and_reports_each_condition() {
    let store = store();
    seed_demo_rules(&store, "test");
    let before = (store.list_rules().unwrap(), rows_of(&store));
    let queued = store.failed_rule_checks().unwrap();
    let definition = RuleDefinition::from_json(&before.0[0].definition_json).unwrap();
    let compiled = compile(&definition).unwrap();
    let rows = run_test(&store, &compiled).unwrap();

    assert!(rows.iter().any(|row| row.truth == Truth::True));
    assert!(rows.iter().any(|row| row.truth == Truth::False));
    let conditions = compiled
        .explain(&RuleInput {
            subject: "",
            from: "",
            recipients: &[],
            account: "",
            body: None,
        })
        .len();
    assert!(rows.iter().all(|row| row.conditions.len() == conditions));
    assert_eq!((store.list_rules().unwrap(), rows_of(&store)), before);
    assert_eq!(store.failed_rule_checks().unwrap(), queued);
    assert!(store.due_rule_checks(i64::MAX, 10).unwrap().is_empty());
}

#[test]
fn demo_states_fill_the_screen() {
    let empty = store();
    seed_demo_rules(&empty, "empty");
    assert!(read_snapshot(&empty).rows.is_empty());

    let history = store();
    seed_demo_rules(&history, "history");
    let snapshot = read_snapshot(&history);
    assert_eq!(snapshot.rows.len(), 3);
    for state in ["pending", "sent", "failed", "unknown"] {
        assert!(snapshot.history.iter().any(|e| e.state == state), "{state}");
    }
}

#[test]
fn alert_badges_survive_a_rename() {
    let store = store();
    seed_demo_rules(&store, "history");
    let badge = |name: &str| {
        let row = read_snapshot(&store)
            .rows
            .into_iter()
            .find(|row| row.rule.name == name)
            .unwrap();
        (row.rule.clone(), row.unknown)
    };
    let (rule, unknown) = badge("Sale");
    assert_eq!(unknown, 1);

    store
        .update_rule(rule.id, "Orders", &rule.definition_json, 0)
        .unwrap();
    assert_eq!(badge("Orders").1, 1);
}

#[test]
fn the_test_run_covers_inbox_and_junk_only() {
    let store = store();
    seed_demo_rules(&store, "test");
    let account = store.list_accounts().unwrap()[0].id;
    for (role, subject) in [("junk", "in junk"), ("archive", "in archive")] {
        let folder_id = store
            .upsert_folder(
                &UpsertFolderInput {
                    account_id: account,
                    remote_id: role.into(),
                    display_name: role.into(),
                    well_known_role: Some(role.into()),
                    unread_count: 0,
                    total_count: 0,
                    imap_uidvalidity: None,
                    imap_last_uid: None,
                },
                0,
            )
            .unwrap();
        store
            .upsert_message_with_options(
                &NewStoredMessage {
                    account_id: account,
                    folder_id,
                    remote_id: subject.into(),
                    internet_message_id: String::new(),
                    received_at: now_epoch_ms(),
                    first_seen_at: now_epoch_ms(),
                    subject: subject.into(),
                    sender_name: String::new(),
                    sender_email: "a@example.com".into(),
                    to_recipients: Vec::new(),
                    cc_recipients: Vec::new(),
                    snippet: String::new(),
                    otp_code: None,
                    priority: "normal".into(),
                    is_read: false,
                    has_attachments: false,
                    size_bytes: 1,
                },
                false,
            )
            .unwrap();
    }
    let definition = templates(TemplateSenders::Anyone).remove(0).definition;
    let rows = run_test(&store, &compile(&definition).unwrap()).unwrap();
    let junk: Vec<_> = rows.iter().filter(|row| row.in_junk).collect();
    assert_eq!(junk.len(), 1);
    assert_eq!(junk[0].subject, "in junk");
    assert!(rows.iter().all(|row| row.subject != "in archive"));
}
