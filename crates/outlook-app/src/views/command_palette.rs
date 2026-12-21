use gpui_kit::component::input::Input;
use gpui_kit::component::*;
use gpui_kit::*;
use outlook_core::AccountStatus;

use crate::keybindings::{
    CTX_PALETTE, PaletteAcceptSuggestion, PaletteClose, PaletteConfirm, PaletteSelectDown,
    PaletteSelectUp, primary_mod_label,
};
use crate::palette::{PaletteMode, PaletteSection};
use crate::state::OutlookAppView;
use crate::views::search_autocomplete::{AutocompleteHost, render_autocomplete_panel};

pub fn render_command_palette(
    view: &OutlookAppView,
    _window: &mut Window,
    cx: &mut Context<OutlookAppView>,
) -> AnyElement {
    let theme = cx.theme();
    let bg = theme.background;
    let border = theme.border;
    let muted = theme.muted_foreground;
    let secondary = theme.secondary;
    let accent_blue = rgb(0x0A66C2);
    let selected_bg: Hsla = hsla(211.0 / 360.0, 0.90, 0.45, 0.12);
    let selected_border: Hsla = hsla(211.0 / 360.0, 0.80, 0.65, 0.55);
    let hover_bg: Hsla = hsla(0.0, 0.0, 0.5, 0.06);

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
                let mut row = div()
                    .id(SharedString::from(format!("pal-item-{idx}")))
                    .h_flex()
                    .items_center()
                    .justify_between()
                    .px_2p5()
                    .py_2()
                    .gap_2p5()
                    .rounded_lg()
                    .border_1()
                    .cursor_pointer()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, window, cx| {
                            cx.stop_propagation();
                            this.execute_palette_item_at(idx, window, cx);
                        }),
                    );

                if is_selected {
                    row = row.bg(selected_bg).border_color(selected_border);
                } else {
                    row = row
                        .border_color(transparent_black())
                        .hover(move |s| s.bg(hover_bg));
                }

                let leading: AnyElement = if let Some(status) = item.status_dot {
                    div()
                        .size(px(8.))
                        .rounded_full()
                        .flex_shrink_0()
                        .bg(palette_status_dot(status))
                        .into_any_element()
                } else {
                    Icon::empty()
                        .path(item.icon)
                        .size_4()
                        .text_color(if is_selected {
                            accent_blue.into()
                        } else {
                            muted
                        })
                        .into_any_element()
                };

                let mut trailing = div().h_flex().flex_shrink_0().items_center().gap_1p5();
                if let Some(badge) = &item.badge {
                    trailing = trailing.child(
                        div()
                            .px_1p5()
                            .py_0p5()
                            .rounded_md()
                            .bg(secondary)
                            .text_xs()
                            .text_color(muted)
                            .child(badge.clone()),
                    );
                }
                if let Some(sc) = &item.shortcut {
                    trailing = trailing.child(
                        div()
                            .px_1p5()
                            .py_0p5()
                            .rounded_md()
                            .bg(bg)
                            .border_1()
                            .border_color(border)
                            .text_xs()
                            .font_semibold()
                            .text_color(muted)
                            .child(sc.clone()),
                    );
                }
                if is_selected {
                    trailing = trailing.child(
                        div()
                            .px_1p5()
                            .py_0p5()
                            .rounded_md()
                            .bg(bg)
                            .border_1()
                            .border_color(selected_border)
                            .text_xs()
                            .font_semibold()
                            .text_color(accent_blue)
                            .child("↵"),
                    );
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
                    .bg(secondary)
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
        let mut pill = div()
            .id(id)
            .px_2p5()
            .py_1()
            .rounded_md()
            .text_xs()
            .cursor_pointer()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    this.set_palette_mode(target, window, cx);
                }),
            )
            .child(label);
        if active {
            pill = pill
                .bg(bg)
                .border_1()
                .border_color(border)
                .font_semibold()
                .text_color(accent_blue);
        } else {
            pill = pill.text_color(muted).hover(move |s| s.bg(hover_bg));
        }
        pill
    };

    div()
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
        .absolute()
        .inset_0()
        .bg(hsla(0.0, 0.0, 0.05, 0.40))
        .flex()
        .items_start()
        .justify_center()
        .pt(px(36.))
        .pb(px(28.))
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|this, _, window, cx| {
                this.close_command_palette(window, cx);
            }),
        )
        .child(
            div()
                .id("command-palette-dialog")
                .v_flex()
                .w(px(660.))
                .max_h_full()
                .rounded_xl()
                .bg(bg)
                .border_1()
                .border_color(border)
                .shadow_lg()
                .overflow_hidden()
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
                                .text_color(accent_blue),
                        )
                        .child(div().flex_1().child(Input::new(&view.palette_input)))
                        .child(
                            div()
                                .h_flex()
                                .flex_shrink_0()
                                .p_0p5()
                                .rounded_lg()
                                .bg(secondary)
                                .gap_0p5()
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
                                )),
                        )
                        .child(
                            div()
                                .id("pal-esc-btn")
                                .px_1p5()
                                .py_0p5()
                                .rounded_md()
                                .bg(secondary)
                                .border_1()
                                .border_color(border)
                                .text_xs()
                                .font_semibold()
                                .text_color(muted)
                                .cursor_pointer()
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(|this, _, window, cx| {
                                        cx.stop_propagation();
                                        this.close_command_palette(window, cx);
                                    }),
                                )
                                .child("ESC"),
                        ),
                )
                .child(body),
        )
        .into_any_element()
}

fn palette_status_dot(status: AccountStatus) -> Rgba {
    match status {
        AccountStatus::Ok => rgb(0x16A34A),
        AccountStatus::NotLoggedIn => rgb(0x6B7280),
        AccountStatus::LoggingIn => rgb(0x2563EB),
        AccountStatus::TokenExpired => rgb(0xD97706),
        AccountStatus::LockedNeedsVerification => rgb(0xDC2626),
        AccountStatus::RateLimited => rgb(0x7C3AED),
        AccountStatus::Error => rgb(0xEF4444),
    }
}
