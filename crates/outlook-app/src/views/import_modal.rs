use gpui_kit::component::button::*;
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::Textarea;
use gpui_kit::component::notification::Notification;
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::tag::Tag;
use gpui_kit::component::*;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use crate::state::OutlookAppView;

pub fn render_import_modal(
    view: &OutlookAppView,
    _window: &mut Window,
    cx: &mut Context<OutlookAppView>,
) -> AnyElement {
    let theme = cx.theme();
    let bg = theme.background;
    let border = theme.border;
    let muted = theme.muted_foreground;
    let secondary = theme.secondary;

    let valid_count = view.import_preview.accounts.len();
    let err_count = view.import_preview.errors.len();

    let mut preview_rows = div().v_flex().gap_1();
    for acct in view.import_preview.accounts.iter().take(40) {
        let status_badge = if acct.refresh_token.is_some() {
            Tag::success().rounded_full().child("Ready (with token)")
        } else {
            Tag::info().rounded_full().child("Needs login")
        };
        preview_rows = preview_rows.child(
            div()
                .h_flex()
                .items_center()
                .justify_between()
                .px_3()
                .py_1()
                .border_b_1()
                .border_color(border)
                .text_xs()
                .child(
                    div()
                        .w(px(40.))
                        .text_color(muted)
                        .child(acct.line.to_string()),
                )
                .child(div().w(px(230.)).truncate().child(acct.email.clone()))
                .child(div().flex_1().text_color(muted).child(acct.format.label()))
                .child(status_badge),
        );
    }
    for err in view.import_preview.errors.iter().take(40) {
        preview_rows = preview_rows.child(
            div()
                .h_flex()
                .items_center()
                .justify_between()
                .px_3()
                .py_1()
                .border_b_1()
                .border_color(border)
                .text_xs()
                .child(div().w(px(40.)).child(err.line.to_string()))
                .child(div().w(px(230.)).text_color(muted).child("(line redacted)"))
                .child(div().flex_1().child(err.reason.clone()))
                .child(Tag::danger().rounded_full().child("Rejected")),
        );
    }

    let tokens_dir_label = view
        .import_tokens_dir
        .as_ref()
        .map(|p| format!("Tokens dir: {}", p.display()))
        .unwrap_or_else(|| "Optional: tokens/<email>.json override".into());

    div()
        .absolute()
        .inset_0()
        .bg(hsla(0.0, 0.0, 0.05, 0.45))
        .flex()
        .items_center()
        .justify_center()
        .child(
            div()
                .v_flex()
                .w(px(760.))
                .max_h(px(500.))
                .overflow_y_scrollbar()
                .rounded_xl()
                .bg(bg)
                .border_1()
                .border_color(border)
                .p_4()
                .gap_2()
                .child(
                    div()
                        .v_flex()
                        .gap_1()
                        .child(div().text_lg().font_semibold().child("Import Outlook Accounts"))
                        .child(div().text_xs().text_color(muted).child(
                            "Paste account lines or choose outlook.txt. Supports with-token and without-token formats.",
                        )),
                )
                .child(
                    div()
                        .h_flex()
                        .items_center()
                        .gap_2()
                        .child(
                            Button::new("imp-pick-file")
                                .outline()
                                .small()
                                .label("Choose .txt File...")
                                .on_click(cx.listener(|this, _, window, cx| {
                                    if let Some(path) = rfd::FileDialog::new()
                                        .add_filter("Text files", &["txt", "csv"])
                                        .pick_file()
                                    {
                                        match std::fs::read_to_string(&path) {
                                            Ok(text) => {
                                                this.import_input.update(cx, |inp, cx| {
                                                    inp.set_value(text, window, cx);
                                                });
                                                this.recompute_import_preview(cx);
                                                cx.notify();
                                            }
                                            Err(e) => {
                                                window.push_notification(
                                                    Notification::error(format!(
                                                        "Failed to read file: {e}"
                                                    )),
                                                    cx,
                                                );
                                            }
                                        }
                                    }
                                })),
                        )
                        .child(
                            Button::new("imp-pick-tokens-dir")
                                .outline()
                                .small()
                                .label("Override Tokens Dir...")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    if let Some(dir) = rfd::FileDialog::new().pick_folder() {
                                        this.import_tokens_dir = Some(dir);
                                        this.recompute_import_preview(cx);
                                        cx.notify();
                                    }
                                })),
                        )
                        .child(
                            Button::new("imp-parse-btn")
                                .outline()
                                .small()
                                .label("Validate / Preview")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.recompute_import_preview(cx);
                                    cx.notify();
                                })),
                        )
                        .child(div().text_xs().text_color(muted).truncate().child(tokens_dir_label)),
                )
                .child(div().h(px(92.)).child(Textarea::new(&view.import_input)))
                .child(
                    div()
                        .h_flex()
                        .items_center()
                        .justify_between()
                        .child(div().text_xs().font_semibold().child(format!(
                            "Parse Preview ({valid_count} valid, {err_count} rejected)"
                        )))
                        .when_some(view.import_override_error.clone(), |el, err| {
                            el.child(Tag::danger().child(err))
                        }),
                )
                .child(
                    div()
                        .v_flex()
                        .h(px(130.))
                        .rounded_md()
                        .border_1()
                        .border_color(border)
                        .child(
                            div()
                                .h_flex()
                                .px_3()
                                .py_1()
                                .bg(secondary)
                                .border_b_1()
                                .border_color(border)
                                .text_xs()
                                .font_semibold()
                                .text_color(muted)
                                .child(div().w(px(40.)).child("LINE"))
                                .child(div().w(px(230.)).child("ACCOUNT"))
                                .child(div().flex_1().child("DETECTED FORMAT / REASON"))
                                .child(div().w(px(120.)).child("RESULT")),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_h_0()
                                .overflow_y_scrollbar()
                                .child(preview_rows),
                        ),
                )
                .child(
                    div()
                        .v_flex()
                        .gap_2()
                        .child(
                            Checkbox::new("imp-chk-replace")
                                .checked(view.import_replace_existing)
                                .label("Replace refresh tokens for existing accounts (OFF by default to protect rotated tokens)")
                                .on_click(cx.listener(|this, checked: &bool, _, cx| {
                                    this.import_replace_existing = *checked;
                                    cx.notify();
                                })),
                        )
                        .child(
                            Checkbox::new("imp-chk-passwords")
                                .checked(view.import_keep_passwords)
                                .label("Store imported passwords encrypted in Vault for login copy helper (OFF by default: discard)")
                                .on_click(cx.listener(|this, checked: &bool, _, cx| {
                                    this.import_keep_passwords = *checked;
                                    this.recompute_import_preview(cx);
                                    cx.notify();
                                })),
                        ),
                )
                .child(
                    div()
                        .h_flex()
                        .items_center()
                        .justify_between()
                        .pt_2()
                        .border_t_1()
                        .border_color(border)
                        .child(
                            div()
                                .text_xs()
                                .text_color(muted)
                                .child("Tokens are AES-256-GCM encrypted using macOS Keychain master key."),
                        )
                        .child(
                            div()
                                .h_flex()
                                .gap_2()
                                .child(
                                    Button::new("imp-cancel")
                                        .outline()
                                        .small()
                                        .label("Cancel")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.show_import_modal = false;
                                            cx.notify();
                                        })),
                                )
                                .child(
                                    Button::new("imp-confirm")
                                        .primary()
                                        .small()
                                        .label(format!("Import {valid_count} Valid"))
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.recompute_import_preview(cx);
                                            if this.import_override_error.is_some() {
                                                window.push_notification(
                                                    Notification::error(
                                                        "Fix token override error before importing",
                                                    ),
                                                    cx,
                                                );
                                                return;
                                            }
                                            let accounts = this.import_preview.accounts.clone();
                                            if accounts.is_empty() {
                                                window.push_notification(
                                                    Notification::warning("No valid accounts to import"),
                                                    cx,
                                                );
                                                return;
                                            }
                                            match this.backend.import_accounts(
                                                &accounts,
                                                this.import_replace_existing,
                                            ) {
                                                Ok(sum) => {
                                                    this.show_import_modal = false;
                                                    this.import_input.update(cx, |inp, cx| {
                                                        inp.set_value("", window, cx);
                                                    });
                                                    this.refresh_from_store(cx);
                                                    window.push_notification(
                                                        Notification::success(format!(
                                                            "Imported {}, replaced {}, skipped {}",
                                                            sum.imported, sum.replaced, sum.skipped
                                                        )),
                                                        cx,
                                                    );
                                                }
                                                Err(e) => {
                                                    window.push_notification(
                                                        Notification::error(format!(
                                                            "Import failed: {e}"
                                                        )),
                                                        cx,
                                                    );
                                                }
                                            }
                                        })),
                                ),
                        ),
                ),
        )
        .into_any_element()
}
