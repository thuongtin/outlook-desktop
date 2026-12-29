//! State of the rules screen and what its buttons do.

use std::time::Duration;

use gpui_kit::component::WindowExt;
use gpui_kit::component::input::InputState;
use gpui_kit::*;
use outlook_core::rules::{
    RULE_VERSION, RuleDefinition, RuleField, RuleNode, RuleOp, TemplateSenders, compile,
};

use crate::bridge::TestRow;
use crate::feedback::error_toast;
use crate::rule_tree::{Node, condition_labels};
use crate::state::{NavTab, OutlookAppView};

const REFRESH_INTERVAL: Duration = Duration::from_secs(2);

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum RulesScreen {
    #[default]
    List,
    History,
    Editor,
    Test,
}

/// The value field of one condition; the view is redrawn when it changes.
pub struct ValueInput {
    pub state: Entity<InputState>,
    _sub: Subscription,
}

/// The rule open in the editor.
pub struct Draft {
    pub id: Option<i64>,
    pub template_key: Option<String>,
    pub name: Entity<InputState>,
    pub tree: Node<ValueInput>,
    _name_sub: Subscription,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub enum BodyLoad {
    #[default]
    Idle,
    Loading(u64),
    Failed,
}

pub struct TestState {
    pub name: String,
    pub definition: RuleDefinition,
    /// One per condition, matching `TestRow::conditions`.
    pub labels: Vec<String>,
    pub rows: Vec<TestRow>,
    pub selected: Option<i64>,
    pub body_load: BodyLoad,
    pub from_editor: bool,
}

#[derive(Default)]
pub struct RulesState {
    pub screen: RulesScreen,
    pub draft: Option<Draft>,
    pub test: Option<TestState>,
    body_generation: u64,
    pub confirm_delete: Option<i64>,
    /// Add templates without the sender domain condition.
    pub any_sender: bool,
    pub scroll: ScrollHandle,
}

#[derive(Debug, Clone, Copy)]
pub enum TreeEdit {
    AddCondition,
    AddGroup,
    ToggleNot,
    ToggleAny,
    Remove,
    MoveUp,
    MoveDown,
    Field(RuleField),
    Op(RuleOp),
}

fn input(
    text: &str,
    placeholder: &'static str,
    window: &mut Window,
    cx: &mut Context<OutlookAppView>,
) -> (Entity<InputState>, Subscription) {
    let text = text.to_owned();
    let state = cx.new(|cx| {
        InputState::new(window, cx)
            .placeholder(placeholder)
            .default_value(text)
    });
    let sub = cx.observe(&state, |_, _, cx| cx.notify());
    (state, sub)
}

fn value_input(text: &str, window: &mut Window, cx: &mut Context<OutlookAppView>) -> ValueInput {
    let (state, _sub) = input(text, "Value", window, cx);
    ValueInput { state, _sub }
}

fn report(result: Result<(), String>, window: &mut Window, cx: &mut Context<OutlookAppView>) {
    if let Err(e) = result {
        window.push_notification(error_toast(e), cx);
    }
    cx.notify();
}

fn blank_rule() -> RuleDefinition {
    RuleDefinition {
        version: RULE_VERSION,
        root: RuleNode::All {
            children: vec![RuleNode::Condition {
                field: RuleField::Subject,
                op: RuleOp::Contains,
                value: String::new(),
            }],
        },
    }
}

impl OutlookAppView {
    pub fn rules_show(&mut self, screen: RulesScreen, cx: &mut Context<Self>) {
        self.rules.screen = screen;
        self.rules.confirm_delete = None;
        if matches!(screen, RulesScreen::List | RulesScreen::History) {
            self.rules.draft = None;
            self.rules.test = None;
        }
        self.rules.scroll.set_offset(point(px(0.), px(0.)));
        cx.notify();
    }

    fn rules_open(
        &mut self,
        id: Option<i64>,
        name: &str,
        definition: &RuleDefinition,
        template_key: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (name, _name_sub) = input(name, "Rule name", window, cx);
        let tree = Node::from_rule(&definition.root, &mut |v| value_input(v, window, cx));
        self.rules.draft = Some(Draft {
            id,
            template_key,
            name,
            tree,
            _name_sub,
        });
        self.rules_show(RulesScreen::Editor, cx);
    }

    pub fn rules_new(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.rules_open(None, "", &blank_rule(), None, window, cx);
    }

    pub fn rules_edit(&mut self, id: i64, window: &mut Window, cx: &mut Context<Self>) {
        let loaded = self.backend.find_rule(id).and_then(|rule| {
            RuleDefinition::from_json(&rule.definition_json)
                .map(|definition| (rule, definition))
                .map_err(|e| e.to_string())
        });
        match loaded {
            Ok((rule, definition)) => self.rules_open(
                Some(id),
                &rule.name,
                &definition,
                rule.template_key,
                window,
                cx,
            ),
            Err(e) => report(Err(e), window, cx),
        }
    }

    pub fn rules_apply(
        &mut self,
        path: &[usize],
        edit: TreeEdit,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(mut draft) = self.rules.draft.take() else {
            return;
        };
        let tree = &mut draft.tree;
        match edit {
            TreeEdit::AddCondition => {
                if tree.can_add_condition(path) {
                    tree.add_condition(path, value_input("", window, cx));
                }
            }
            TreeEdit::AddGroup => {
                if tree.can_add_group(path) {
                    tree.add_group(path, value_input("", window, cx));
                }
            }
            TreeEdit::ToggleNot => {
                tree.toggle_not(path);
            }
            TreeEdit::ToggleAny => {
                if let Some(Node::Group { any, .. }) = tree.get_mut(path) {
                    *any = !*any;
                }
            }
            TreeEdit::Remove => {
                tree.remove(path);
            }
            TreeEdit::MoveUp => {
                tree.move_sibling(path, false);
            }
            TreeEdit::MoveDown => {
                tree.move_sibling(path, true);
            }
            TreeEdit::Field(new_field) => {
                if let Some(Node::Condition { field, op, .. }) = tree.get_mut(path) {
                    *field = new_field;
                    if !crate::rule_tree::ops_for(new_field).any(|o| o == *op) {
                        *op = RuleOp::Contains;
                    }
                }
            }
            TreeEdit::Op(new_op) => {
                if let Some(Node::Condition { op, .. }) = tree.get_mut(path) {
                    *op = new_op;
                }
            }
        }
        self.rules.draft = Some(draft);
        cx.notify();
    }

    pub fn rules_draft_definition(&self, cx: &App) -> Option<RuleDefinition> {
        let draft = self.rules.draft.as_ref()?;
        Some(RuleDefinition {
            version: RULE_VERSION,
            root: draft
                .tree
                .to_rule(&|v: &ValueInput| v.state.read(cx).value().to_string()),
        })
    }

    pub fn rules_save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(definition), Some(draft)) =
            (self.rules_draft_definition(cx), self.rules.draft.as_ref())
        else {
            return;
        };
        let name = draft.name.read(cx).value();
        let saved =
            self.backend
                .save_rule(draft.id, &name, &definition, draft.template_key.as_deref());
        match saved {
            Ok(_) => self.rules_show(RulesScreen::List, cx),
            Err(e) => report(Err(e), window, cx),
        }
    }

    fn rules_run_test(
        &mut self,
        name: String,
        definition: RuleDefinition,
        from_editor: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let rows = compile(&definition)
            .map_err(|e| e.to_string())
            .and_then(|compiled| self.backend.test_rule(&compiled));
        match rows {
            Ok(rows) => {
                // A reader download for another row can refresh this test
                // while the expanded card still has its own request pending.
                let previous = self.rules.test.take();
                let selected = previous
                    .as_ref()
                    .and_then(|t| t.selected)
                    .and_then(|id| rows.iter().find(|row| row.message_id == id));
                let body_load = previous
                    .filter(|_| selected.is_some_and(|row| !row.has_body))
                    .map_or(BodyLoad::Idle, |t| t.body_load);
                let selected = selected.map(|row| row.message_id);
                self.rules.test = Some(TestState {
                    name,
                    labels: condition_labels(&definition.root),
                    definition,
                    rows,
                    selected,
                    body_load,
                    from_editor,
                });
                self.rules.screen = RulesScreen::Test;
                cx.notify();
            }
            Err(e) => report(Err(e), window, cx),
        }
    }

    pub fn rules_test_draft(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(definition) = self.rules_draft_definition(cx) else {
            return;
        };
        let name = self
            .rules
            .draft
            .as_ref()
            .map(|d| d.name.read(cx).value().to_string())
            .unwrap_or_default();
        self.rules.test = None;
        self.rules_run_test(name, definition, true, window, cx);
    }

    pub fn rules_test_saved(&mut self, id: i64, window: &mut Window, cx: &mut Context<Self>) {
        let loaded = self.backend.find_rule(id).and_then(|rule| {
            RuleDefinition::from_json(&rule.definition_json)
                .map(|definition| (rule.name, definition))
                .map_err(|e| e.to_string())
        });
        match loaded {
            Ok((name, definition)) => {
                self.rules.test = None;
                self.rules_run_test(name, definition, false, window, cx);
            }
            Err(e) => report(Err(e), window, cx),
        }
    }

    pub fn rules_load_body(&mut self, id: i64, cx: &mut Context<Self>) {
        if let Some(test) = &mut self.rules.test
            && test.selected == Some(id)
        {
            self.rules.body_generation = self.rules.body_generation.wrapping_add(1);
            let request = self.rules.body_generation;
            test.body_load = BodyLoad::Loading(request);
            self.backend.trigger_rule_body(id, request);
            cx.notify();
        }
    }

    /// Runs the open test again after a mail body arrived.
    pub fn rules_body_loaded(
        &mut self,
        message_id: i64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Running the test shows its screen, so only do it while that screen is open.
        let showing = self.rules.screen == RulesScreen::Test;
        let Some(test) = self.rules.test.as_ref().filter(|_| showing) else {
            return;
        };
        if test
            .rows
            .iter()
            .any(|row| row.message_id == message_id && !row.has_body)
        {
            let (name, definition, from_editor) =
                (test.name.clone(), test.definition.clone(), test.from_editor);
            self.rules_run_test(name, definition, from_editor, window, cx);
        }
    }

    pub fn rules_set_enabled(
        &mut self,
        id: i64,
        enabled: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let result = self.backend.set_rule_enabled(id, enabled);
        report(result, window, cx);
    }

    pub fn rules_duplicate(&mut self, id: i64, window: &mut Window, cx: &mut Context<Self>) {
        let result = self.backend.duplicate_rule(id);
        report(result, window, cx);
    }

    pub fn rules_delete(&mut self, id: i64, window: &mut Window, cx: &mut Context<Self>) {
        self.rules.confirm_delete = None;
        let result = self.backend.delete_rule(id);
        report(result, window, cx);
    }

    pub fn rules_add_template(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        let senders = if self.rules.any_sender {
            TemplateSenders::Anyone
        } else {
            TemplateSenders::Marketplaces
        };
        let result = self.backend.add_rule_template(key, senders);
        report(result, window, cx);
    }

    pub fn rules_resend(&mut self, id: i64, window: &mut Window, cx: &mut Context<Self>) {
        let result = self.backend.resend_alert(id);
        report(result, window, cx);
    }

    pub fn rules_retry_checks(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let result = self.backend.retry_failed_rule_checks();
        report(result, window, cx);
    }

    /// Delivery results are written by background workers, so the list and history are
    /// redrawn on a timer while they are on screen.
    pub fn start_rules_refresh(&self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(REFRESH_INTERVAL).await;
                let alive = this.update(cx, |view, cx| {
                    let live =
                        matches!(view.rules.screen, RulesScreen::List | RulesScreen::History);
                    if live && view.active_tab == NavTab::Rules {
                        cx.notify();
                    }
                });
                if alive.is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    /// Opens one of the sub-screens at start, for screenshots. Demo data only.
    pub fn rules_launch(&mut self, state: &str, window: &mut Window, cx: &mut Context<Self>) {
        let first = self
            .backend
            .rules_snapshot()
            .rows
            .first()
            .map(|r| r.rule.id);
        match (state, first) {
            ("history", _) => self.rules_show(RulesScreen::History, cx),
            ("editor" | "regex", Some(id)) => self.rules_edit(id, window, cx),
            ("test", Some(id)) => {
                self.rules_test_saved(id, window, cx);
                if let Some(test) = self.rules.test.as_mut() {
                    test.selected = test.rows.first().map(|row| row.message_id);
                }
            }
            _ => {}
        }
        if state == "regex"
            && let Some(draft) = self.rules.draft.as_mut()
            && let Some(Node::Condition { op, value, .. }) = first_condition(&mut draft.tree)
        {
            *op = RuleOp::Regex;
            value
                .state
                .update(cx, |input, cx| input.set_value("order (#", window, cx));
        }
    }
}

fn first_condition(node: &mut Node<ValueInput>) -> Option<&mut Node<ValueInput>> {
    match node {
        Node::Condition { .. } => Some(node),
        Node::Group { children, .. } => children.iter_mut().find_map(first_condition),
    }
}
