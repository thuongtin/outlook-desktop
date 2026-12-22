use std::sync::Arc;

use gpui_kit::component::button::*;
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::Textarea;
use gpui_kit::component::scroll::{ScrollableElement, Scrollbar};
use gpui_kit::component::*;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use crate::feedback::error_toast;
use crate::import_state::{PreviewFilter, PreviewRow, filtered_row_count_for, preview_row_at};
use crate::state::OutlookAppView;
use crate::ui;

const INPUT_AREA_HEIGHT_PX: f32 = 112.0;
const PREVIEW_TABLE_HEIGHT_PX: f32 = 168.0;
const PREVIEW_ROW_HEIGHT_PX: f32 = 28.0;

fn format_byte_size(bytes: usize) -> String {
    if bytes >= 1_048_576 {
        format!("{:.1} MB", bytes as f64 / 1_048_576.0)
    } else if bytes >= 1024 {
        format!("{:.1} KB", bytes as f64 / 1024.0)
    } else {
        format!("{bytes} B")
    }
}

pub fn render_import_modal(
    view: &OutlookAppView,
    _window: &mut Window,
    cx: &mut Context<OutlookAppView>,
) -> AnyElement {
    let theme = cx.theme();
    let border = theme.border;
    let muted = theme.muted_foreground;
    let secondary = ui::color(ui::palette(cx).surface);
    let mono_font = theme.mono_font_family.clone();

    let modal = &view.import_modal;
    let valid_count = modal.preview.accounts.len();
    let err_count = modal.preview.errors.len();
    let total_parsed = valid_count + err_count;
    let filtered_count = modal.filtered_row_count();
    let has_input = modal.has_input();
    let masked_visible = modal.is_masked_summary_visible();
    let is_parsing = modal.is_parsing;
    let is_importing = modal.is_importing();
    let active_filter = modal.preview_filter;

    let tokens_dir_label = modal
        .tokens_dir
        .as_ref()
        .map(|p| format!("Tokens dir: {}", p.display()))
        .unwrap_or_else(|| "Optional: tokens/<email>.json override".into());

    let preview_title = if is_parsing {
        format!("Parse Preview ({valid_count} valid, {err_count} rejected) · Parsing...")
    } else if let Some(ms) = modal.last_parse_ms {
        format!("Parse Preview ({valid_count} valid, {err_count} rejected) · {ms:.1} ms")
    } else {
        format!("Parse Preview ({valid_count} valid, {err_count} rejected)")
    };

    let input_section = if masked_visible {
        render_masked_summary_box(view, border, secondary, muted, mono_font.clone(), cx)
    } else {
        render_raw_editor_box(view, mono_font, cx)
    };

    let preview_body: AnyElement = if filtered_count == 0 {
        let empty_msg = if is_parsing {
            "Parsing account lines in the background..."
        } else if !has_input {
            "Paste account lines above or choose a .txt file to preview."
        } else {
            "No rows match the selected filter."
        };
        div()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .text_xs()
            .text_color(muted)
            .child(empty_msg)
            .into_any_element()
    } else {
        let preview_arc = Arc::clone(&modal.preview);
        div()
            .relative()
            .size_full()
            .overflow_hidden()
            .child(
                uniform_list(
                    "import-preview-list",
                    filtered_count,
                    move |range, _window, cx| {
                        let mut items = Vec::with_capacity(range.len());
                        for ix in range {
                            let Some(row) = preview_row_at(&preview_arc, active_filter, ix) else {
                                continue;
                            };
                            items.push(render_preview_row(row, border, muted, cx));
                        }
                        items
                    },
                )
                .track_scroll(&modal.preview_scroll)
                .size_full(),
            )
            .child(Scrollbar::vertical(&modal.preview_scroll))
            .into_any_element()
    };

    let confirm_label = if is_importing {
        "Importing...".to_owned()
    } else if is_parsing {
        "Import Valid...".to_owned()
    } else {
        format!("Import {valid_count} Valid")
    };

    div()
        .absolute()
        .inset_0()
        // Nothing behind the overlay gets clicks, hover or scrolling.
        .occlude()
        .bg(ui::scrim())
        .flex()
        .items_center()
        .justify_center()
        .p_4()
        .child(
            ui::floating(cx)
                .w(px(780.))
                .max_w_full()
                .max_h_full()
                .child(
                    div()
                        .v_flex()
                        .flex_shrink_0()
                        .px_4()
                        .pt_4()
                        .pb_2()
                        .gap_1()
                        .child(
                            div()
                                .text_lg()
                                .font_semibold()
                                .child("Import Outlook Accounts"),
                        )
                        .child(div().text_xs().text_color(muted).child(
                            "Paste account lines or choose outlook.txt. Passwords and refresh tokens are masked by default.",
                        )),
                )
                .child(
                    div()
                        .flex_1()
                        .min_h_0()
                        .w_full()
                        .overflow_y_scrollbar()
                        .child(
                            div()
                                .v_flex()
                                .w_full()
                                .px_4()
                                .py_1()
                                .gap_2()
                                .child(render_toolbar(view, muted, tokens_dir_label, cx))
                                .child(input_section)
                                .child(
                                    div()
                                        .h_flex()
                                        .flex_shrink_0()
                                        .items_center()
                                        .justify_between()
                                        .gap_2()
                                        .child(
                                            div()
                                                .text_xs()
                                                .font_semibold()
                                                .truncate()
                                                .child(preview_title),
                                        )
                                        .child(
                                            ui::segment_track(cx)
                                                .flex_shrink_0()
                                                .when_some(
                                                    modal.override_error.clone(),
                                                    |el, err| el.child(ui::badge(err, ui::palette(cx).danger)),
                                                )
                                                .child(render_filter_button(
                                                    "imp-filter-all",
                                                    format!("All ({total_parsed})"),
                                                    active_filter == PreviewFilter::All,
                                                    PreviewFilter::All,
                                                    cx,
                                                ))
                                                .child(render_filter_button(
                                                    "imp-filter-valid",
                                                    format!("Valid ({valid_count})"),
                                                    active_filter == PreviewFilter::Valid,
                                                    PreviewFilter::Valid,
                                                    cx,
                                                ))
                                                .child(render_filter_button(
                                                    "imp-filter-rejected",
                                                    format!("Rejected ({err_count})"),
                                                    active_filter == PreviewFilter::Rejected,
                                                    PreviewFilter::Rejected,
                                                    cx,
                                                )),
                                        ),
                                )
                                .child(
                                    div()
                                        .v_flex()
                                        .flex_shrink_0()
                                        .h(px(PREVIEW_TABLE_HEIGHT_PX))
                                        .rounded_md()
                                        .border_1()
                                        .border_color(border)
                                        .overflow_hidden()
                                        .child(
                                            div()
                                                .h_flex()
                                                .flex_shrink_0()
                                                .h(px(26.))
                                                .items_center()
                                                .px_3()
                                                .bg(secondary)
                                                .border_b_1()
                                                .border_color(border)
                                                .text_xs()
                                                .font_semibold()
                                                .text_color(muted)
                                                .child(div().w(px(52.)).flex_shrink_0().child("LINE"))
                                                .child(
                                                    div()
                                                        .w(px(230.))
                                                        .flex_shrink_0()
                                                        .child("ACCOUNT"),
                                                )
                                                .child(
                                                    div()
                                                        .flex_1()
                                                        .min_w_0()
                                                        .child("DETECTED FORMAT / REASON"),
                                                )
                                                .child(
                                                    div()
                                                        .w(px(136.))
                                                        .flex_shrink_0()
                                                        .flex()
                                                        .justify_end()
                                                        .child("RESULT"),
                                                ),
                                        )
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_h_0()
                                                .w_full()
                                                .overflow_hidden()
                                                .child(preview_body),
                                        ),
                                )
                                .child(
                                    div()
                                        .v_flex()
                                        .flex_shrink_0()
                                        .pb_1()
                                        .gap_1()
                                        .child(
                                            Checkbox::new("imp-chk-replace")
                                                .checked(modal.replace_existing)
                                                .disabled(is_importing)
                                                .label("Replace refresh tokens for existing accounts (OFF by default to protect rotated tokens)")
                                                .on_click(cx.listener(|this, checked: &bool, _, cx| {
                                                    if this.import_modal.is_importing() {
                                                        return;
                                                    }
                                                    this.import_modal.replace_existing = *checked;
                                                    cx.notify();
                                                })),
                                        )
                                        .child(
                                            Checkbox::new("imp-chk-passwords")
                                                .checked(modal.keep_passwords)
                                                .disabled(is_importing)
                                                .label("Store imported passwords encrypted in Vault for login copy helper (OFF by default: discard)")
                                                .on_click(cx.listener(|this, checked: &bool, window, cx| {
                                                    if this.import_modal.is_importing() {
                                                        return;
                                                    }
                                                    this.import_modal.keep_passwords = *checked;
                                                    this.schedule_import_parse(0, window, cx);
                                                    cx.notify();
                                                })),
                                        ),
                                ),
                        ),
                )
                .child(
                    div()
                        .h_flex()
                        .flex_shrink_0()
                        .items_center()
                        .justify_between()
                        .px_4()
                        .pt_2()
                        .pb_4()
                        .border_t_1()
                        .border_color(border)
                        .child(
                            div()
                                .text_xs()
                                .text_color(muted)
                                .truncate()
                                .child(if cfg!(target_os = "windows") {
                                    "Tokens are AES-256-GCM encrypted using a Windows DPAPI protected master key."
                                } else {
                                    "Tokens are AES-256-GCM encrypted using macOS Keychain master key."
                                }),
                        )
                        .child(
                            div()
                                .h_flex()
                                .flex_shrink_0()
                                .gap_2()
                                .child(
                                    Button::new("imp-cancel")
                                        .secondary()
                                        .small()
                                        .disabled(is_importing)
                                        .label("Cancel")
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            if this.import_modal.is_importing() {
                                                return;
                                            }
                                            this.close_import_modal(window, cx);
                                        })),
                                )
                                .child(
                                    Button::new("imp-confirm")
                                        .primary()
                                        .small()
                                        .disabled(is_importing || (!has_input && filtered_row_count_for(&modal.preview, PreviewFilter::Valid) == 0))
                                        .label(confirm_label)
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.confirm_import_accounts(window, cx);
                                        })),
                                ),
                        ),
                ),
        )
        .into_any_element()
}

fn render_toolbar(
    view: &OutlookAppView,
    muted: Hsla,
    tokens_dir_label: String,
    cx: &mut Context<OutlookAppView>,
) -> AnyElement {
    let modal = &view.import_modal;
    let has_input = modal.has_input();
    let show_raw = modal.show_raw_editor;
    let is_importing = modal.is_importing();

    div()
        .h_flex()
        .flex_shrink_0()
        .items_center()
        .gap_2()
        .child(
            Button::new("imp-pick-file")
                .secondary()
                .small()
                .disabled(is_importing)
                .label("Choose .txt File...")
                .on_click(cx.listener(|this, _, window, cx| {
                    if this.import_modal.is_importing() {
                        return;
                    }
                    let session = this.import_modal.session();
                    this.pick_then(
                        window,
                        cx,
                        |dialog| dialog.add_filter("Text files", &["txt", "csv"]).pick_file(),
                        move |this, file, window, cx| {
                            if !this.import_modal.accepts_pick(session) {
                                return;
                            }
                            match std::fs::read_to_string(file.path()) {
                                Ok(text) => {
                                    this.load_import_raw_text(text, true, 0, window, cx);
                                }
                                Err(e) => {
                                    window.push_notification(
                                        error_toast(format!("Failed to read file: {e}")),
                                        cx,
                                    );
                                }
                            }
                        },
                    );
                })),
        )
        .child(
            Button::new("imp-paste-btn")
                .secondary()
                .small()
                .disabled(is_importing)
                .label(if has_input {
                    "Paste / Replace"
                } else {
                    "Paste Clipboard"
                })
                .on_click(cx.listener(|this, _, window, cx| {
                    this.paste_import_from_clipboard(window, cx);
                })),
        )
        .when(has_input || show_raw, |el| {
            el.child(
                Button::new("imp-toggle-raw")
                    .secondary()
                    .small()
                    .disabled(is_importing)
                    .label(if show_raw {
                        "Mask / Hide Raw"
                    } else {
                        "Show / Edit Raw"
                    })
                    .on_click(cx.listener(|this, _, window, cx| {
                        if this.import_modal.is_importing() {
                            return;
                        }
                        this.toggle_import_raw_editor(window, cx);
                    })),
            )
            .child(
                Button::new("imp-clear-btn")
                    .secondary()
                    .small()
                    .disabled(is_importing)
                    .label("Clear")
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.clear_import_modal(window, cx);
                    })),
            )
        })
        .child(
            Button::new("imp-pick-tokens-dir")
                .secondary()
                .small()
                .disabled(is_importing)
                .label("Override Tokens Dir...")
                .on_click(cx.listener(|this, _, window, cx| {
                    if this.import_modal.is_importing() {
                        return;
                    }
                    let session = this.import_modal.session();
                    this.pick_then(
                        window,
                        cx,
                        |dialog| dialog.pick_folder(),
                        move |this, dir, window, cx| {
                            if !this.import_modal.accepts_pick(session) {
                                return;
                            }
                            this.import_modal.tokens_dir = Some(dir.path().to_path_buf());
                            this.schedule_import_parse(0, window, cx);
                            cx.notify();
                        },
                    );
                })),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_xs()
                .text_color(muted)
                .truncate()
                .child(tokens_dir_label),
        )
        .into_any_element()
}

fn render_masked_summary_box(
    view: &OutlookAppView,
    border: Hsla,
    secondary: Hsla,
    muted: Hsla,
    mono_font: SharedString,
    _cx: &mut Context<OutlookAppView>,
) -> AnyElement {
    let modal = &view.import_modal;
    let summary = &modal.masked_summary;
    let count_label = format!(
        "{} lines pasted ({}) · Secrets masked",
        summary.non_empty_lines,
        format_byte_size(summary.total_bytes),
    );
    let remaining = summary
        .non_empty_lines
        .saturating_sub(summary.masked_samples.len());

    let mut samples_col = div().v_flex().gap_0p5().min_w_0().overflow_hidden();
    for sample in &summary.masked_samples {
        samples_col = samples_col.child(
            div()
                .font_family(mono_font.clone())
                .text_xs()
                .line_height(px(18.))
                .truncate()
                .child(sample.clone()),
        );
    }
    if remaining > 0 {
        samples_col = samples_col.child(
            div()
                .text_xs()
                .line_height(px(16.))
                .text_color(muted)
                .truncate()
                .child(format!(
                    "...and {remaining} more lines (review full list in Parse Preview below or click Show / Edit Raw)"
                )),
        );
    }

    div()
        .v_flex()
        .flex_shrink_0()
        .h(px(INPUT_AREA_HEIGHT_PX))
        .w_full()
        .rounded_md()
        .border_1()
        .border_color(border)
        .bg(secondary)
        .px_3()
        .py_2()
        .gap_1()
        .overflow_hidden()
        .child(
            div()
                .h_flex()
                .flex_shrink_0()
                .items_center()
                .justify_between()
                .gap_2()
                .child(
                    div()
                        .text_xs()
                        .font_semibold()
                        .truncate()
                        .child(count_label),
                )
                .child(ui::badge("Masked", ui::palette(_cx).busy)),
        )
        .child(samples_col)
        .into_any_element()
}

fn render_raw_editor_box(
    view: &OutlookAppView,
    mono_font: SharedString,
    cx: &mut Context<OutlookAppView>,
) -> AnyElement {
    let weak_view = cx.weak_entity();
    let is_importing = view.import_modal.is_importing();
    div()
        .flex_shrink_0()
        .h(px(INPUT_AREA_HEIGHT_PX))
        .w_full()
        .overflow_hidden()
        .child(
            Textarea::new(&view.import_input)
                .bg(ui::field_fill(cx))
                .h(px(INPUT_AREA_HEIGHT_PX))
                .readonly(is_importing)
                .font_family(mono_font)
                .text_xs()
                .on_paste(move |clipboard, window, cx| {
                    weak_view
                        .update(cx, |this, cx| {
                            this.handle_import_textarea_paste(clipboard, window, cx)
                        })
                        .unwrap_or(false)
                }),
        )
        .into_any_element()
}

fn render_filter_button(
    id: &'static str,
    label: String,
    selected: bool,
    target: PreviewFilter,
    cx: &mut Context<OutlookAppView>,
) -> AnyElement {
    let btn = ui::segment(Button::new(id).small().label(label), selected, cx);
    btn.on_click(cx.listener(move |this, _, _, cx| {
        this.import_modal.preview_filter = target;
        this.import_modal
            .preview_scroll
            .scroll_to_item(0, ScrollStrategy::Top);
        cx.notify();
    }))
    .into_any_element()
}

fn render_preview_row(row: PreviewRow<'_>, border: Hsla, muted: Hsla, cx: &App) -> AnyElement {
    match row {
        PreviewRow::Valid(acct) => {
            let status_badge = if acct.refresh_token.is_some() {
                ui::badge("Ready (with token)", ui::palette(cx).ok)
            } else {
                ui::badge("Needs login", ui::palette(cx).idle)
            };
            div()
                .h_flex()
                .h(px(PREVIEW_ROW_HEIGHT_PX))
                .w_full()
                .items_center()
                .gap_2()
                .px_3()
                .border_b_1()
                .border_color(border)
                .text_xs()
                .overflow_hidden()
                .child(
                    div()
                        .w(px(44.))
                        .flex_shrink_0()
                        .text_color(muted)
                        .truncate()
                        .child(acct.line.to_string()),
                )
                .child(
                    div()
                        .w(px(222.))
                        .flex_shrink_0()
                        .truncate()
                        .child(acct.email.clone()),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_color(muted)
                        .truncate()
                        .child(acct.format.label()),
                )
                .child(
                    div()
                        .w(px(136.))
                        .flex_shrink_0()
                        .flex()
                        .justify_end()
                        .child(status_badge),
                )
                .into_any_element()
        }
        PreviewRow::Rejected(err) => div()
            .h_flex()
            .h(px(PREVIEW_ROW_HEIGHT_PX))
            .w_full()
            .items_center()
            .gap_2()
            .px_3()
            .border_b_1()
            .border_color(border)
            .text_xs()
            .overflow_hidden()
            .child(
                div()
                    .w(px(44.))
                    .flex_shrink_0()
                    .text_color(muted)
                    .truncate()
                    .child(err.line.to_string()),
            )
            .child(
                div()
                    .w(px(222.))
                    .flex_shrink_0()
                    .text_color(muted)
                    .truncate()
                    .child("(line redacted)"),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child(err.reason.clone()),
            )
            .child(
                div()
                    .w(px(136.))
                    .flex_shrink_0()
                    .flex()
                    .justify_end()
                    .child(ui::badge("Rejected", ui::palette(cx).danger)),
            )
            .into_any_element(),
    }
}
