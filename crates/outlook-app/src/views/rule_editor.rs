//! Editor of the nested conditions.

use gpui_kit::component::button::*;
use gpui_kit::component::input::Input;
use gpui_kit::component::menu::{DropdownMenu, PopupMenuItem};
use gpui_kit::component::*;
use gpui_kit::*;
use outlook_core::rules::compile;

use crate::rule_tree::{FIELDS, Node, field_label, op_label, ops_for, sentence};
use crate::rules_state::{RulesScreen, TreeEdit, ValueInput};
use crate::state::OutlookAppView;
use crate::ui;

pub fn render(view: &OutlookAppView, cx: &mut Context<OutlookAppView>) -> Div {
    let mut body = div().v_flex();
    let Some(draft) = view.rules.draft.as_ref() else {
        return body;
    };
    let definition = view.rules_draft_definition(cx);
    let error = definition
        .as_ref()
        .and_then(|d| compile(d).err())
        .map(|e| e.to_string());
    let unnamed = draft.name.read(cx).value().trim().is_empty();

    body = body
        .child(div().text_sm().font_medium().child("Name"))
        .child(Input::new(&draft.name).bg(ui::field_fill(cx)))
        .child(node_row(&draft.tree, &draft.tree, &mut Vec::new(), cx));

    let mut summary = ui::panel(cx)
        .child(div().text_sm().font_semibold().child("This rule matches"))
        .children(
            definition
                .as_ref()
                .map(|d| div().text_sm().child(sentence(&d.root))),
        );
    if let Some(error) = &error {
        summary = summary.child(
            div()
                .text_xs()
                .text_color(cx.theme().danger)
                .child(error.clone()),
        );
    }
    body = body.child(summary).child(ui::note(
        "Matching ignores letter case. Text conditions also ignore accents; regex keeps them.",
        cx,
    ));

    body.child(
        div()
            .h_flex()
            .gap_2()
            .child(
                Button::new("rule-save")
                    .small()
                    .primary()
                    .label("Save")
                    .disabled(error.is_some() || unnamed)
                    .on_click(cx.listener(|this, _, window, cx| this.rules_save(window, cx))),
            )
            .child(
                Button::new("rule-test")
                    .small()
                    .secondary()
                    .label("Test")
                    .disabled(error.is_some())
                    .on_click(cx.listener(|this, _, window, cx| this.rules_test_draft(window, cx))),
            )
            .child(
                Button::new("rule-cancel")
                    .small()
                    .ghost()
                    .label("Cancel")
                    .on_click(cx.listener(|this, _, _, cx| this.rules_show(RulesScreen::List, cx))),
            ),
    )
}

/// A button that applies one edit to the node at `path`.
fn edit_button(
    path: &[usize],
    name: &str,
    label: &'static str,
    edit: TreeEdit,
    cx: &mut Context<OutlookAppView>,
) -> Button {
    let id = SharedString::from(format!("node-{path:?}-{name}"));
    let path = path.to_vec();
    Button::new(id)
        .small()
        .label(label)
        .on_click(cx.listener(move |this, _, window, cx| {
            this.rules_apply(&path, edit, window, cx);
        }))
}

fn dropdown(
    path: &[usize],
    name: &str,
    current: &'static str,
    options: Vec<(&'static str, TreeEdit)>,
    cx: &mut Context<OutlookAppView>,
) -> impl IntoElement {
    let id = SharedString::from(format!("node-{path:?}-{name}"));
    let path = path.to_vec();
    let view = cx.entity().downgrade();
    Button::new(id)
        .small()
        .secondary()
        .label(current)
        .icon(Icon::empty().path("icons/chevron-down.svg"))
        .dropdown_menu_with_anchor(Anchor::TopLeft, move |mut menu, _window, _cx| {
            for &(label, edit) in &options {
                let (view, path) = (view.clone(), path.clone());
                let mut item = PopupMenuItem::new(label).on_click(move |_, window, cx| {
                    let _ = view.update(cx, |this, cx| {
                        this.rules_apply(&path, edit, window, cx);
                    });
                });
                if label == current {
                    item = item.icon(Icon::empty().path("icons/check.svg"));
                }
                menu = menu.item(item);
            }
            menu
        })
}

/// One menu per node, for everything but the root: move up, move down, delete.
fn node_menu(
    tree: &Node<ValueInput>,
    path: &[usize],
    cx: &mut Context<OutlookAppView>,
) -> Option<impl IntoElement> {
    if path.is_empty() {
        return None;
    }
    let items = [
        ("Move up", TreeEdit::MoveUp, tree.can_move(path, false)),
        ("Move down", TreeEdit::MoveDown, tree.can_move(path, true)),
        ("Delete", TreeEdit::Remove, true),
    ];
    let id = SharedString::from(format!("node-{path:?}-menu"));
    let path = path.to_vec();
    let view = cx.entity().downgrade();
    let button = Button::new(id)
        .small()
        .ghost()
        .icon(Icon::empty().path("icons/ellipsis.svg"))
        .tooltip("Move or delete")
        .dropdown_menu_with_anchor(Anchor::TopRight, move |mut menu, _window, _cx| {
            for (label, edit, enabled) in items {
                let (view, path) = (view.clone(), path.clone());
                menu = menu.item(PopupMenuItem::new(label).disabled(!enabled).on_click(
                    move |_, window, cx| {
                        let _ = view.update(cx, |this, cx| {
                            this.rules_apply(&path, edit, window, cx);
                        });
                    },
                ));
            }
            menu
        });
    Some(button)
}

/// Quiet while off; a filled danger chip once the node is negated.
fn not_button(
    tree: &Node<ValueInput>,
    path: &[usize],
    negated: bool,
    cx: &mut Context<OutlookAppView>,
) -> Button {
    let button = edit_button(path, "not", "NOT", TreeEdit::ToggleNot, cx)
        .disabled(!tree.can_toggle_not(path));
    if negated {
        button.danger().font_bold()
    } else {
        button.ghost().text_color(cx.theme().muted_foreground)
    }
}

/// The word that joins two neighbours of a group.
fn joiner(any: bool, cx: &App) -> Div {
    let p = ui::palette(cx);
    let (label, tone) = if any {
        ("OR", p.limited)
    } else {
        ("AND", p.busy)
    };
    div().h_flex().child(ui::badge(label, tone))
}

fn node_row(
    tree: &Node<ValueInput>,
    node: &Node<ValueInput>,
    path: &mut Vec<usize>,
    cx: &mut Context<OutlookAppView>,
) -> AnyElement {
    match node {
        Node::Condition {
            negated,
            field,
            op,
            value,
        } => {
            let fields = FIELDS
                .iter()
                .map(|&f| (field_label(f), TreeEdit::Field(f)))
                .collect();
            let ops = ops_for(*field)
                .map(|o| (op_label(o), TreeEdit::Op(o)))
                .collect();
            div()
                .h_flex()
                .flex_wrap()
                .gap_2()
                .items_center()
                .child(not_button(tree, path, *negated, cx))
                .child(dropdown(path, "field", field_label(*field), fields, cx))
                .child(dropdown(path, "op", op_label(*op), ops, cx))
                .child(
                    div()
                        .flex_1()
                        .min_w(px(160.))
                        .child(Input::new(&value.state).bg(ui::field_fill(cx))),
                )
                .children(node_menu(tree, path, cx))
                .into_any_element()
        }
        Node::Group {
            negated,
            any,
            children,
        } => {
            let p = ui::palette(cx);
            let any_label = if *any {
                "Any of these (OR)"
            } else {
                "All of these (AND)"
            };
            // The rail down the left side shows where a group starts and ends.
            let rail = match (*negated, *any) {
                (true, _) => p.danger,
                (false, true) => p.limited,
                (false, false) => p.busy,
            };
            let toggle = edit_button(path, "any", any_label, TreeEdit::ToggleAny, cx)
                .secondary()
                .font_semibold();
            let mut group = div()
                .v_flex()
                .w_full()
                .gap_2()
                .p_3()
                .rounded(px(ui::theme::RADIUS_LG as f32))
                .bg(ui::color(if path.len().is_multiple_of(2) {
                    p.surface
                } else {
                    p.canvas
                }))
                .border_l(px(3.))
                .border_color(ui::color(rail.text))
                .child(
                    div()
                        .h_flex()
                        .gap_2()
                        .items_center()
                        .child(not_button(tree, path, *negated, cx))
                        .child(toggle)
                        .child(div().flex_1())
                        .children(node_menu(tree, path, cx)),
                );
            for (index, child) in children.iter().enumerate() {
                if index > 0 {
                    group = group.child(joiner(*any, cx));
                }
                path.push(index);
                group = group.child(node_row(tree, child, path, cx));
                path.pop();
            }
            group
                .child(
                    div()
                        .h_flex()
                        .gap_2()
                        .child(
                            edit_button(path, "add", "+ Condition", TreeEdit::AddCondition, cx)
                                .secondary()
                                .disabled(!tree.can_add_condition(path)),
                        )
                        .child(
                            edit_button(path, "group", "+ Group", TreeEdit::AddGroup, cx)
                                .ghost()
                                .disabled(!tree.can_add_group(path)),
                        ),
                )
                .into_any_element()
        }
    }
}
