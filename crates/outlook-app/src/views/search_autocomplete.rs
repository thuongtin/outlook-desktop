use gpui_kit::component::*;
use gpui_kit::*;

use crate::autocomplete::{AutocompleteState, SuggestionKind};
use crate::state::OutlookAppView;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AutocompleteHost {
    SearchBox,
    CommandPalette,
}

pub fn render_autocomplete_panel(
    ac: &AutocompleteState,
    scroll_handle: &ScrollHandle,
    host: AutocompleteHost,
    cx: &mut Context<OutlookAppView>,
) -> AnyElement {
    let theme = cx.theme();
    let border = theme.border;
    let muted = theme.muted_foreground;
    let secondary = theme.secondary;
    let bg = theme.background;
    let accent_blue = rgb(0x0A66C2);
    let selected_bg: Hsla = hsla(211.0 / 360.0, 0.90, 0.45, 0.12);
    let selected_border: Hsla = hsla(211.0 / 360.0, 0.80, 0.65, 0.55);
    let hover_bg: Hsla = hsla(0.0, 0.0, 0.5, 0.06);
    let badge_bg = hsla(211.0 / 360.0, 0.85, 0.50, 0.13);

    let selected_idx = ac.nav.current(ac.suggestions.len());

    let max_h = match host {
        AutocompleteHost::SearchBox => px(280.),
        AutocompleteHost::CommandPalette => px(320.),
    };
    let scroll_id = match host {
        AutocompleteHost::SearchBox => "search-ac-scroll",
        AutocompleteHost::CommandPalette => "palette-mail-ac-scroll",
    };

    let mut list = div()
        .id(scroll_id)
        .v_flex()
        .w_full()
        .max_h(max_h)
        .overflow_y_scroll()
        .track_scroll(scroll_handle)
        .p_2()
        .gap_0p5();
    if ac.suggestions.is_empty() {
        let hint = if let Some(op) = &ac.active_operator {
            format!("No matching {op}: suggestions yet. Keep typing or press Enter to search.")
        } else {
            "Type keywords or operators (from:, to:, subject:, has:otp, is:unread, before:, after:)."
                .to_owned()
        };
        list = list.child(div().px_3().py_3().text_xs().text_color(muted).child(hint));
    } else {
        let mut last_kind: Option<SuggestionKind> = None;
        for (idx, item) in ac.suggestions.iter().enumerate() {
            if last_kind != Some(item.kind) {
                last_kind = Some(item.kind);
                let mut hdr = div()
                    .h_flex()
                    .items_center()
                    .justify_between()
                    .px_2p5()
                    .pt_2()
                    .pb_1()
                    .child(
                        div()
                            .text_xs()
                            .font_semibold()
                            .text_color(muted)
                            .child(item.kind.section_title()),
                    );
                if item.kind == SuggestionKind::RecentSearch {
                    let clear_id = match host {
                        AutocompleteHost::SearchBox => "ac-search-clear-recents",
                        AutocompleteHost::CommandPalette => "ac-palette-clear-recents",
                    };
                    hdr = hdr.child(
                        div()
                            .id(clear_id)
                            .px_1p5()
                            .py_0p5()
                            .rounded_md()
                            .cursor_pointer()
                            .text_xs()
                            .font_medium()
                            .text_color(accent_blue)
                            .hover(move |s| s.bg(hover_bg))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _, window, cx| {
                                    cx.stop_propagation();
                                    this.clear_recent_searches(window, cx);
                                }),
                            )
                            .child("Clear recent"),
                    );
                }
                list = list.child(hdr);
            }

            let is_selected = selected_idx == Some(idx);
            let row_id = SharedString::from(format!(
                "ac-{}-{idx}",
                match host {
                    AutocompleteHost::SearchBox => "s",
                    AutocompleteHost::CommandPalette => "p",
                }
            ));

            let mut row = div()
                .id(row_id)
                .h_flex()
                .items_center()
                .justify_between()
                .px_2p5()
                .py_1p5()
                .gap_2()
                .rounded_md()
                .border_1()
                .cursor_pointer()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        match host {
                            AutocompleteHost::SearchBox => {
                                this.accept_search_autocomplete_index(idx, window, cx);
                            }
                            AutocompleteHost::CommandPalette => {
                                this.accept_palette_autocomplete_index(idx, window, cx);
                            }
                        }
                    }),
                )
                .child(
                    div()
                        .h_flex()
                        .items_center()
                        .gap_2()
                        .flex_1()
                        .min_w_0()
                        .child(
                            div()
                                .flex_shrink_0()
                                .px_1p5()
                                .py_0p5()
                                .rounded_md()
                                .bg(if is_selected { badge_bg } else { secondary })
                                .text_xs()
                                .font_semibold()
                                .text_color(if is_selected {
                                    accent_blue.into()
                                } else {
                                    muted
                                })
                                .child(item.badge.clone()),
                        )
                        .child(
                            div()
                                .text_sm()
                                .font_medium()
                                .truncate()
                                .child(item.label.clone()),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_xs()
                                .text_color(muted)
                                .truncate()
                                .child(item.detail.clone()),
                        ),
                );

            if is_selected {
                row = row.bg(selected_bg).border_color(selected_border).child(
                    div()
                        .flex_shrink_0()
                        .px_1p5()
                        .py_0p5()
                        .rounded_md()
                        .bg(bg)
                        .border_1()
                        .border_color(selected_border)
                        .text_xs()
                        .font_semibold()
                        .text_color(accent_blue)
                        .child("Tab"),
                );
            } else {
                row = row
                    .border_color(transparent_black())
                    .hover(move |s| s.bg(hover_bg));
            }

            list = list.child(row);
        }
    }

    let footer = div()
        .h_flex()
        .flex_shrink_0()
        .items_center()
        .justify_between()
        .px_3()
        .py_1p5()
        .bg(secondary)
        .border_t_1()
        .border_color(border)
        .text_xs()
        .text_color(muted)
        .child("↑↓ Navigate · Tab Accept · ↵ Search · Esc Close")
        .child(div().child(format!(
            "{} suggestion{}",
            ac.suggestions.len(),
            if ac.suggestions.len() == 1 { "" } else { "s" }
        )));

    let mut container = div()
        .v_flex()
        .w_full()
        .bg(bg)
        .overflow_hidden()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());

    if host == AutocompleteHost::SearchBox {
        container = container
            .rounded_lg()
            .border_1()
            .border_color(border)
            .shadow_lg();
    }

    container.child(list).child(footer).into_any_element()
}
