use gpui_kit::component::input::Input;
use gpui_kit::component::*;
use gpui_kit::*;

use crate::keybindings::{
    CTX_PALETTE, PaletteAcceptSuggestion, PaletteClose, PaletteConfirm, PaletteSelectDown,
    PaletteSelectUp, primary_mod_label,
};
use crate::palette::{PaletteMode, PaletteSection};
use crate::state::OutlookAppView;
use crate::ui;
use crate::views::search_autocomplete::{AutocompleteHost, render_autocomplete_panel};

pub fn render_command_palette(
    view: &OutlookAppView,
    _window: &mut Window,
    cx: &mut Context<OutlookAppView>,
) -> AnyElement {
    let p = ui::palette(cx);
    let theme = cx.theme();
    let border = theme.border;
    let muted = theme.muted_foreground;
    let accent = ui::color(p.accent_text);
    let chrome = ui::color(p.chrome);

    let raw_query = view.palette_input.read(cx).value().to_string();
    let in_mail_mode = view.palette.is_mail_search_active(&raw_query);

    let body: AnyElement = if in_mail_mode {
        render_autocomplete_panel(
            &view.palette.mail_autocomplete,
            &view.palette_mail_scroll,
            AutocompleteHost::CommandPalette,
            cx,
        )
    } else {
        let selected_idx = view.palette.nav.current(view.palette.items.len());
        let mut list = div()
            .id("palette-results-scroll")
            .v_flex()
            .w_full()
            .flex_1()
            .min_h_0()
            .max_h(px(330.))
            .overflow_y_scroll()
            .track_scroll(&view.palette_scroll)
            .p_2()
            .gap_0p5();
        if view.palette.items.is_empty() {
            list = list.child(
                div()
                    .px_4()
                    .py_6()
                    .text_sm()
                    .text_color(muted)
                    .child("No matching accounts, folders, or actions."),
            );
        } else {
            let mut last_section: Option<PaletteSection> = None;
            for (idx, item) in view.palette.items.iter().enumerate() {
                if last_section != Some(item.section) {
                    last_section = Some(item.section);
                    list = list.child(
                        div()
                            .px_2p5()
                            .pt_2()
                            .pb_1()
                            .text_xs()
                            .font_semibold()
                            .text_color(muted)
                            .child(
                                item.section
                                    .label(view.palette.total_account_matches, view.accounts.len()),
                            ),
                    );
                }

                let is_selected = selected_idx == Some(idx);
                let row = div()
                    .id(SharedString::from(format!("pal-item-{idx}")))
                    .h_flex()
                    .items_center()
                    .justify_between()
                    .h(px(44.))
                    .flex_shrink_0()
                    .px_2p5()
                    .gap_2p5()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, window, cx| {
                            cx.stop_propagation();
                            this.execute_palette_item_at(idx, window, cx);
                        }),
                    );
                let mut row = ui::list_row(row, is_selected, cx);

                let leading: AnyElement = if let Some(status) = item.status_dot {
                    ui::status_dot(status, cx).into_any_element()
                } else {
                    Icon::empty()
                        .path(item.icon)
                        .size_4()
                        .text_color(if is_selected { accent } else { muted })
                        .into_any_element()
                };

                let mut trailing = div().h_flex().flex_shrink_0().items_center().gap_1p5();
                if let Some(badge) = &item.badge {
                    trailing = trailing.child(ui::badge(badge.clone(), ui::palette(cx).idle));
                }
                if let Some(sc) = &item.shortcut {
                    trailing = trailing.child(ui::keycap(sc.clone(), cx));
                }
                if is_selected {
                    trailing = trailing.child(ui::keycap("↵", cx));
                }

                row = row
                    .child(
                        div()
                            .h_flex()
                            .items_center()
                            .gap_2p5()
                            .flex_1()
                            .min_w_0()
                            .child(leading)
                            .child(
                                div()
                                    .v_flex()
                                    .flex_1()
                                    .min_w_0()
                                    .child(
                                        div()
                                            .text_sm()
                                            .font_semibold()
                                            .truncate()
                                            .child(item.title.clone()),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(muted)
                                            .truncate()
                                            .child(item.subtitle.clone()),
                                    ),
                            ),
                    )
                    .child(trailing);

                list = list.child(row);
            }
        }

        div()
            .v_flex()
            .w_full()
            .flex_1()
            .min_h_0()
            .overflow_hidden()
            .child(list)
            .child(
                div()
                    .h_flex()
                    .flex_shrink_0()
                    .items_center()
                    .justify_between()
                    .px_3()
                    .py_2()
                    // The dialog clips to a square, so the footer rounds itself.
                    .rounded_b(px(ui::theme::RADIUS_LG as f32 - 1.))
                    .bg(chrome)
                    .border_t_1()
                    .border_color(border)
                    .text_xs()
                    .text_color(muted)
                    .child("↑↓ Navigate · ↵ Select · / Mail search · Esc Close")
                    .child(format!("{} toggle", primary_mod_label("K"))),
            )
            .into_any_element()
    };

    let mode_pill = |id: &'static str, label: &'static str, active: bool, target: PaletteMode| {
        let pill = div()
            .id(id)
            .px_2p5()
            .py_1()
            .text_xs()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    this.set_palette_mode(target, window, cx);
                }),
            )
            .child(label);
        let pill = ui::list_row(pill, active, cx);
        if active {
            pill.font_semibold().text_color(accent)
        } else {
            pill.text_color(muted)
        }
    };
    let mode_track = ui::segment_track(cx)
        .flex_shrink_0()
        .child(mode_pill(
            "pal-mode-all",
            "All",
            !in_mail_mode,
            PaletteMode::All,
        ))
        .child(mode_pill(
            "pal-mode-mail",
            "Search Mail",
            in_mail_mode,
            PaletteMode::SearchMail,
        ));
    let esc = div()
        .id("pal-esc-btn")
        .cursor_pointer()
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|this, _, window, cx| {
                cx.stop_propagation();
                this.close_command_palette(window, cx);
            }),
        )
        .child(ui::keycap("ESC", cx));
    let dialog = ui::floating(cx);

    let top = view.overlay_top();
    let layer = div()
        .id("command-palette-backdrop")
        .key_context(CTX_PALETTE)
        .on_action(cx.listener(|this, _: &PaletteSelectUp, _, cx| {
            this.step_palette_up(cx);
        }))
        .on_action(cx.listener(|this, _: &PaletteSelectDown, _, cx| {
            this.step_palette_down(cx);
        }))
        .on_action(
            cx.listener(|this, _: &PaletteAcceptSuggestion, window, cx| {
                this.accept_palette_tab(window, cx);
            }),
        )
        .on_action(cx.listener(|this, _: &PaletteConfirm, window, cx| {
            this.confirm_palette_enter(window, cx);
        }))
        .on_action(cx.listener(|this, _: &PaletteClose, window, cx| {
            this.close_command_palette(window, cx);
        }))
        .flex()
        .items_start()
        .justify_center()
        // Keeps the dialog where it was when the layer starts lower.
        .pt((px(36.) - top).max(px(8.)))
        .pb(px(28.))
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|this, _, window, cx| {
                this.close_command_palette(window, cx);
            }),
        )
        .child(
            dialog
                .id("command-palette-dialog")
                .w(px(660.))
                .max_h_full()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(
                    div()
                        .h_flex()
                        .items_center()
                        .gap_2()
                        .px_3p5()
                        .py_2p5()
                        .border_b_1()
                        .border_color(border)
                        .child(
                            Icon::empty()
                                .path("icons/search.svg")
                                .size_4()
                                .text_color(accent),
                        )
                        .child(
                            div()
                                .flex_1()
                                .child(Input::new(&view.palette_input).bg(ui::field_fill(cx))),
                        )
                        .child(mode_track)
                        .child(esc),
                )
                .child(body),
        );

    ui::modal_layer(top, layer).into_any_element()
}
