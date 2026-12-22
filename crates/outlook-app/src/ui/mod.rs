//! Shared look of the app: tokens in [`theme`], building blocks here.

pub mod theme;

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{ActiveTheme as _, StyledExt as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use outlook_core::AccountStatus;

pub use theme::{Tone, color, palette};

/// The meaning color of an account status. The label always travels with it.
pub fn status_tone(status: AccountStatus, cx: &App) -> Tone {
    let p = palette(cx);
    match status {
        AccountStatus::Ok => p.ok,
        AccountStatus::NotLoggedIn => p.idle,
        AccountStatus::LoggingIn => p.busy,
        AccountStatus::TokenExpired => p.warn,
        AccountStatus::LockedNeedsVerification | AccountStatus::Error => p.danger,
        AccountStatus::RateLimited => p.limited,
    }
}

pub fn status_dot(status: AccountStatus, cx: &App) -> Div {
    div()
        .size(px(7.))
        .rounded_full()
        .flex_shrink_0()
        .bg(color(status_tone(status, cx).text))
}

#[derive(IntoElement)]
pub struct StatusBadge(pub AccountStatus);

impl RenderOnce for StatusBadge {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let tone = status_tone(self.0, cx);
        div()
            .flex_shrink_0()
            .px_1p5()
            .py_0p5()
            .rounded(px(theme::RADIUS as f32))
            .bg(color(tone.fill))
            .text_xs()
            .font_medium()
            .text_color(color(tone.text))
            .child(self.0.label())
    }
}

/// A count next to a label. Filled with the accent only for unread mail.
pub fn count_pill(count: impl ToString, unread: bool, cx: &App) -> Div {
    let p = palette(cx);
    let (fill, text) = if unread {
        (p.accent, 0xFFFFFF)
    } else {
        (p.control, p.text_muted)
    };
    div()
        .flex_shrink_0()
        .px_1p5()
        .rounded_full()
        .bg(color(fill))
        .text_xs()
        .font_semibold()
        .text_color(color(text))
        .child(count.to_string())
}

/// A verification code. Monospaced, so digits line up and do not get mistaken.
pub fn code_chip(code: impl Into<SharedString>, cx: &App) -> Div {
    let tone = palette(cx).code;
    div()
        .flex_shrink_0()
        .px_1p5()
        .rounded(px(theme::RADIUS as f32))
        .bg(color(tone.fill))
        .text_xs()
        .font_semibold()
        .font_family(cx.theme().mono_font_family.clone())
        .text_color(color(tone.text))
        .child(code.into())
}

/// One choice among peers: a plain button until it is the selected one.
pub fn segment(button: Button, selected: bool, cx: &App) -> Button {
    let p = palette(cx);
    let button = button.ghost();
    if selected {
        button
            .bg(color(p.selected))
            .text_color(color(p.accent_text))
            .font_semibold()
    } else {
        button
    }
}

/// Fill for text fields. gpui-component derives the dark fill from the border
/// color, which turns a 3:1 border into a gray box.
pub fn field_fill(cx: &App) -> Hsla {
    color(palette(cx).canvas)
}

/// The track that holds a row of [`segment`] buttons.
pub fn segment_track(cx: &App) -> Div {
    let p = palette(cx);
    div()
        .h_flex()
        .flex_wrap()
        .items_center()
        .p_0p5()
        .gap_0p5()
        .rounded(px(theme::RADIUS as f32 + 2.))
        .bg(color(p.canvas))
        .border_1()
        .border_color(color(p.border))
}

/// The 52px bar at the top of a screen.
pub fn page_header(cx: &App) -> Div {
    div()
        .h_flex()
        .flex_shrink_0()
        .items_center()
        .justify_between()
        .gap_3()
        .h(px(52.))
        .px_5()
        .border_b_1()
        .border_color(cx.theme().border)
}

pub fn page_title(title: impl Into<SharedString>) -> Div {
    div().text_base().font_semibold().child(title.into())
}

/// A titled group of rows on a filled surface.
pub fn section(title: &'static str, rows: Vec<AnyElement>, cx: &App) -> Div {
    let border = cx.theme().border;
    let mut group = div()
        .v_flex()
        .w_full()
        .px_4()
        .rounded(px(theme::RADIUS_LG as f32))
        .bg(color(palette(cx).surface));
    for (index, row) in rows.into_iter().enumerate() {
        group = group.child(
            div()
                .py_3()
                .w_full()
                .min_w_0()
                .when(index > 0, |el| el.border_t_1().border_color(border))
                .child(row),
        );
    }
    div()
        .v_flex()
        .w_full()
        .gap_2()
        .child(div().px_1().text_sm().font_semibold().child(title))
        .child(group)
}

/// Label and explanation on the left, control on the right. The control drops
/// below the text when the window is too narrow for both.
pub fn setting_row(
    label: impl Into<SharedString>,
    description: impl Into<SharedString>,
    control: impl IntoElement,
    cx: &App,
) -> AnyElement {
    div()
        .h_flex()
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap_3()
        .child(
            div()
                .v_flex()
                .flex_1()
                .min_w(px(240.))
                .child(div().text_sm().font_medium().child(label.into()))
                .child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(description.into()),
                ),
        )
        .child(div().flex_shrink_0().max_w_full().child(control))
        .into_any_element()
}

/// An on/off filter: a quiet button until it is switched on.
pub fn toggle(button: Button, on: bool, cx: &App) -> Button {
    if on {
        segment(button, true, cx)
    } else {
        button.secondary()
    }
}

/// A short state word on its soft fill.
pub fn badge(label: impl Into<SharedString>, tone: Tone) -> Div {
    div()
        .flex_shrink_0()
        .px_1p5()
        .py_0p5()
        .rounded(px(theme::RADIUS as f32))
        .bg(color(tone.fill))
        .text_xs()
        .font_medium()
        .text_color(color(tone.text))
        .child(label.into())
}

/// A keyboard key named in a hint.
pub fn keycap(label: impl Into<SharedString>, cx: &App) -> Div {
    let p = palette(cx);
    div()
        .flex_shrink_0()
        .px_1p5()
        .rounded(px(theme::RADIUS as f32))
        .border_1()
        .border_color(color(p.border))
        .bg(color(p.raised))
        .text_xs()
        .font_medium()
        .text_color(color(p.text_muted))
        .child(label.into())
}

/// Selection and hover of a clickable list row.
pub fn list_row(row: Stateful<Div>, selected: bool, cx: &App) -> Stateful<Div> {
    let p = palette(cx);
    let row = row.rounded(px(theme::RADIUS as f32)).cursor_pointer();
    if selected {
        row.bg(color(p.selected))
    } else {
        row.hover(move |s| s.bg(color(p.control)))
    }
}

/// Dims the window behind a dialog.
pub fn scrim() -> Hsla {
    hsla(0.0, 0.0, 0.04, 0.45)
}

/// The surface of a dialog or floating panel.
pub fn floating(cx: &App) -> Div {
    let p = palette(cx);
    div()
        .v_flex()
        .overflow_hidden()
        .rounded(px(theme::RADIUS_LG as f32))
        .bg(color(p.raised))
        .border_1()
        .border_color(color(p.border))
        .shadow_lg()
}

/// A block of related content, set apart by fill instead of a border.
pub fn panel(cx: &App) -> Div {
    div()
        .v_flex()
        .w_full()
        .p_4()
        .gap_2()
        .rounded(px(theme::RADIUS_LG as f32))
        .bg(color(palette(cx).surface))
}

/// Secondary explanation under or beside something.
pub fn note(text: impl Into<SharedString>, cx: &App) -> Div {
    div()
        .text_xs()
        .text_color(cx.theme().muted_foreground)
        .child(text.into())
}
