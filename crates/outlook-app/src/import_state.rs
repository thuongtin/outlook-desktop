use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui_kit::component::input::InputEvent;
use gpui_kit::component::notification::Notification;
use gpui_kit::component::*;
use gpui_kit::*;
use outlook_core::import::{
    ImportMaskedSummary, ImportParseError, ImportParseOptions, ImportParseResult,
    ParsedImportAccount, apply_token_overrides, parse_import_text, summarize_import_input,
};
use outlook_store::ImportSummary;

use crate::feedback::error_toast;
use crate::state::OutlookAppView;

pub const IMPORT_PARSE_DEBOUNCE_MS: u64 = 200;
const MASKED_SUMMARY_SAMPLE_LINES: usize = 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PreviewFilter {
    #[default]
    All,
    Valid,
    Rejected,
}

#[derive(Debug, Clone, Copy)]
pub enum PreviewRow<'a> {
    Valid(&'a ParsedImportAccount),
    Rejected(&'a ImportParseError),
}

#[derive(Debug, Clone)]
pub struct ImportParseJobOutcome {
    pub result: ImportParseResult,
    pub override_error: Option<String>,
    pub elapsed_ms: f64,
}

pub fn run_import_parse_job(
    raw_text: Arc<str>,
    options: ImportParseOptions,
    tokens_dir: Option<PathBuf>,
) -> ImportParseJobOutcome {
    let start = Instant::now();
    let mut parsed = parse_import_text(&raw_text, options);
    let mut override_error = None;
    if let Some(dir) = tokens_dir
        && let Err(err) = apply_token_overrides(&mut parsed.accounts, &dir)
    {
        override_error = Some(err);
    }
    ImportParseJobOutcome {
        result: parsed,
        override_error,
        elapsed_ms: start.elapsed().as_secs_f64() * 1000.0,
    }
}

pub fn should_mask_pasted_payload(text: &str) -> bool {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return false;
    }
    trimmed.contains('\n')
        || trimmed.contains('|')
        || trimmed.contains(':')
        || trimmed.contains("M.C")
}

pub struct ImportModalState {
    pub open: bool,
    /// Counts closes, so a late file dialog result can be told apart.
    session: u64,
    pub raw_text: Arc<str>,
    pub masked_summary: ImportMaskedSummary,
    pub show_raw_editor: bool,
    pub syncing_editor: bool,
    pub tokens_dir: Option<PathBuf>,
    pub replace_existing: bool,
    pub keep_passwords: bool,
    pub preview_filter: PreviewFilter,
    pub preview: Arc<ImportParseResult>,
    pub override_error: Option<String>,
    pub parse_generation: u64,
    pub draft_generation: u64,
    pub import_generation: u64,
    pub active_import_generation: Option<u64>,
    pub is_parsing: bool,
    pub last_parse_ms: Option<f64>,
    pub preview_scroll: UniformListScrollHandle,
}

impl ImportModalState {
    pub fn new(open: bool) -> Self {
        Self {
            open,
            session: 0,
            raw_text: Arc::from(""),
            masked_summary: ImportMaskedSummary::default(),
            show_raw_editor: false,
            syncing_editor: false,
            tokens_dir: None,
            replace_existing: false,
            keep_passwords: false,
            preview_filter: PreviewFilter::All,
            preview: Arc::new(ImportParseResult {
                accounts: Vec::new(),
                errors: Vec::new(),
            }),
            override_error: None,
            parse_generation: 0,
            draft_generation: 0,
            import_generation: 0,
            active_import_generation: None,
            is_parsing: false,
            last_parse_ms: None,
            preview_scroll: UniformListScrollHandle::new(),
        }
    }

    pub fn close(&mut self) {
        self.open = false;
        self.session = self.session.wrapping_add(1);
    }

    /// Taken when a file dialog is opened, to pass to `accepts_pick`.
    pub fn session(&self) -> u64 {
        self.session
    }

    /// Whether the modal that asked for a file is still there to take it.
    pub fn accepts_pick(&self, session: u64) -> bool {
        self.open && self.session == session && !self.is_importing()
    }

    pub fn is_importing(&self) -> bool {
        self.active_import_generation.is_some()
    }

    pub fn has_input(&self) -> bool {
        !self.raw_text.trim().is_empty()
    }

    pub fn is_masked_summary_visible(&self) -> bool {
        self.has_input() && !self.show_raw_editor
    }

    pub fn set_raw_text(&mut self, text: String, mask_if_non_empty: bool) {
        let summary = summarize_import_input(&text, MASKED_SUMMARY_SAMPLE_LINES);
        let non_empty = summary.non_empty_lines > 0 || !text.trim().is_empty();
        self.raw_text = Arc::from(text);
        self.masked_summary = summary;
        self.draft_generation = self.draft_generation.wrapping_add(1);
        if mask_if_non_empty {
            self.show_raw_editor = false;
        } else if non_empty {
            // Keep the raw editor open while the user is typing manually.
            self.show_raw_editor = true;
        }
    }

    pub fn begin_import(&mut self) -> Option<(u64, u64)> {
        if self.is_importing() {
            return None;
        }
        self.import_generation = self.import_generation.wrapping_add(1);
        let import_gen = self.import_generation;
        self.active_import_generation = Some(import_gen);
        Some((import_gen, self.draft_generation))
    }

    /// Completes an in-flight import job and returns whether the draft is still the exact
    /// one captured when the job started (so callers only clear/close matching drafts).
    pub fn finish_import(&mut self, import_gen: u64, captured_draft_gen: u64) -> bool {
        if self.active_import_generation == Some(import_gen) {
            self.active_import_generation = None;
        }
        self.draft_generation == captured_draft_gen
    }

    /// Advances generation so any in-flight parse result is discarded on arrival.
    /// Returns `Some(generation)` when a background parse should run, or `None` when empty.
    pub fn begin_parse(&mut self) -> Option<u64> {
        self.parse_generation = self.parse_generation.wrapping_add(1);
        if self.raw_text.trim().is_empty() {
            self.preview = Arc::new(ImportParseResult {
                accounts: Vec::new(),
                errors: Vec::new(),
            });
            self.override_error = None;
            self.is_parsing = false;
            self.last_parse_ms = None;
            return None;
        }
        self.is_parsing = true;
        Some(self.parse_generation)
    }

    pub fn is_generation_current(&self, generation: u64) -> bool {
        self.parse_generation == generation
    }

    pub fn apply_parse_outcome(&mut self, generation: u64, outcome: ImportParseJobOutcome) -> bool {
        if generation != self.parse_generation {
            return false;
        }
        self.preview = Arc::new(outcome.result);
        self.override_error = outcome.override_error;
        self.is_parsing = false;
        self.last_parse_ms = Some(outcome.elapsed_ms);
        true
    }

    pub fn cancel_pending_parse(&mut self) {
        self.parse_generation = self.parse_generation.wrapping_add(1);
        self.is_parsing = false;
    }

    pub fn clear(&mut self) {
        self.parse_generation = self.parse_generation.wrapping_add(1);
        self.draft_generation = self.draft_generation.wrapping_add(1);
        self.raw_text = Arc::from("");
        self.masked_summary = ImportMaskedSummary::default();
        self.show_raw_editor = false;
        self.preview_filter = PreviewFilter::All;
        self.preview = Arc::new(ImportParseResult {
            accounts: Vec::new(),
            errors: Vec::new(),
        });
        self.override_error = None;
        self.is_parsing = false;
        self.last_parse_ms = None;
    }

    pub fn filtered_row_count(&self) -> usize {
        filtered_row_count_for(&self.preview, self.preview_filter)
    }

    pub fn seed_demo_preview(&mut self, raw: &str) {
        self.set_raw_text(raw.to_owned(), true);
        let outcome = run_import_parse_job(
            Arc::clone(&self.raw_text),
            ImportParseOptions::default(),
            None,
        );
        let parse_gen = self.begin_parse().unwrap_or(self.parse_generation);
        let _ = self.apply_parse_outcome(parse_gen, outcome);
    }
}

pub fn filtered_row_count_for(preview: &ImportParseResult, filter: PreviewFilter) -> usize {
    match filter {
        PreviewFilter::All => preview.accounts.len() + preview.errors.len(),
        PreviewFilter::Valid => preview.accounts.len(),
        PreviewFilter::Rejected => preview.errors.len(),
    }
}

pub fn preview_row_at(
    preview: &ImportParseResult,
    filter: PreviewFilter,
    idx: usize,
) -> Option<PreviewRow<'_>> {
    match filter {
        PreviewFilter::All => {
            if idx < preview.accounts.len() {
                preview.accounts.get(idx).map(PreviewRow::Valid)
            } else {
                preview
                    .errors
                    .get(idx - preview.accounts.len())
                    .map(PreviewRow::Rejected)
            }
        }
        PreviewFilter::Valid => preview.accounts.get(idx).map(PreviewRow::Valid),
        PreviewFilter::Rejected => preview.errors.get(idx).map(PreviewRow::Rejected),
    }
}

impl OutlookAppView {
    pub fn open_import_modal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.import_modal.open = true;
        if self.import_modal.has_input() {
            self.schedule_import_parse(0, window, cx);
        }
        cx.notify();
    }

    pub fn close_import_modal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.import_modal.open {
            return;
        }
        self.import_modal.close();
        self.import_modal.cancel_pending_parse();
        if self.import_modal.show_raw_editor {
            let current = self.import_input.read(cx).value().to_string();
            if current.as_str() != self.import_modal.raw_text.as_ref() {
                self.import_modal.set_raw_text(current, true);
            } else {
                self.import_modal.show_raw_editor = false;
            }
            self.set_import_editor_silently(String::new(), window, cx);
        }
        cx.notify();
    }

    fn set_import_editor_silently(
        &mut self,
        text: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.import_modal.syncing_editor = true;
        self.import_input.update(cx, |inp, cx| {
            inp.set_value(text, window, cx);
        });
        self.import_modal.syncing_editor = false;
    }

    pub fn load_import_raw_text(
        &mut self,
        text: String,
        mask_by_default: bool,
        debounce_ms: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.import_modal.is_importing() {
            return;
        }
        self.import_modal.set_raw_text(text, mask_by_default);
        if self.import_modal.is_masked_summary_visible() {
            self.set_import_editor_silently(String::new(), window, cx);
        } else if self.import_modal.show_raw_editor {
            let raw = self.import_modal.raw_text.to_string();
            self.set_import_editor_silently(raw, window, cx);
        }
        self.import_modal.preview_filter = PreviewFilter::All;
        self.import_modal
            .preview_scroll
            .scroll_to_item(0, ScrollStrategy::Top);
        self.schedule_import_parse(debounce_ms, window, cx);
        cx.notify();
    }

    pub fn clear_import_modal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.import_modal.is_importing() {
            return;
        }
        self.import_modal.clear();
        self.set_import_editor_silently(String::new(), window, cx);
        cx.notify();
    }

    pub fn toggle_import_raw_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.import_modal.show_raw_editor {
            let current = self.import_input.read(cx).value().to_string();
            let changed = current.as_str() != self.import_modal.raw_text.as_ref();
            self.import_modal.set_raw_text(current, true);
            self.import_modal.show_raw_editor = false;
            self.set_import_editor_silently(String::new(), window, cx);
            if changed {
                self.schedule_import_parse(0, window, cx);
            }
        } else {
            self.import_modal.show_raw_editor = true;
            let raw = self.import_modal.raw_text.to_string();
            self.set_import_editor_silently(raw, window, cx);
            self.import_input
                .update(cx, |inp, cx| inp.focus(window, cx));
        }
        cx.notify();
    }

    pub fn paste_import_from_clipboard(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.import_modal.is_importing() {
            return;
        }
        let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) else {
            window.push_notification(Notification::warning("Clipboard has no text to paste"), cx);
            return;
        };
        if text.trim().is_empty() {
            window.push_notification(Notification::warning("Clipboard text is empty"), cx);
            return;
        }
        self.load_import_raw_text(text, true, 0, window, cx);
    }

    pub fn handle_import_textarea_paste(
        &mut self,
        clipboard: &ClipboardItem,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.import_modal.is_importing() {
            return true;
        }
        if self.import_modal.show_raw_editor {
            return false;
        }
        let Some(text) = clipboard.text() else {
            return false;
        };
        if !should_mask_pasted_payload(&text) {
            return false;
        }
        self.load_import_raw_text(text, true, 0, window, cx);
        true
    }

    pub fn on_import_input_event(
        &mut self,
        _input: &Entity<gpui_kit::component::input::TextareaState>,
        event: &InputEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.import_modal.open
            || self.import_modal.syncing_editor
            || self.import_modal.is_importing()
        {
            return;
        }
        if matches!(event, InputEvent::Change) {
            let text = self.import_input.read(cx).value().to_string();
            self.import_modal.set_raw_text(text, false);
            self.schedule_import_parse(IMPORT_PARSE_DEBOUNCE_MS, window, cx);
            cx.notify();
        }
    }

    pub fn schedule_import_parse(
        &mut self,
        debounce_ms: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(generation) = self.import_modal.begin_parse() else {
            cx.notify();
            return;
        };
        let raw_text = Arc::clone(&self.import_modal.raw_text);
        let options = ImportParseOptions {
            allow_custom_client_id: self.settings.allow_custom_client_id,
            keep_passwords: self.import_modal.keep_passwords,
        };
        let tokens_dir = self.import_modal.tokens_dir.clone();

        cx.spawn_in(window, async move |this, cx| {
            if debounce_ms > 0 {
                cx.background_executor()
                    .timer(Duration::from_millis(debounce_ms))
                    .await;
            }
            let still_current = this
                .read_with(cx, |view, _| {
                    view.import_modal.open && view.import_modal.is_generation_current(generation)
                })
                .unwrap_or(false);
            if !still_current {
                return;
            }

            let outcome = cx
                .background_executor()
                .spawn(async move { run_import_parse_job(raw_text, options, tokens_dir) })
                .await;

            let _ = this.update_in(cx, |view, _, cx| {
                if view.import_modal.apply_parse_outcome(generation, outcome) {
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub fn confirm_import_accounts(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.import_modal.is_importing() {
            return;
        }
        if self.import_modal.show_raw_editor {
            let current = self.import_input.read(cx).value().to_string();
            if current.as_str() != self.import_modal.raw_text.as_ref() {
                self.import_modal.set_raw_text(current, false);
            }
        }
        if !self.import_modal.has_input() {
            window.push_notification(Notification::warning("No valid accounts to import"), cx);
            return;
        }

        let Some((import_gen, captured_draft_gen)) = self.import_modal.begin_import() else {
            return;
        };
        let raw_text = Arc::clone(&self.import_modal.raw_text);
        let options = ImportParseOptions {
            allow_custom_client_id: self.settings.allow_custom_client_id,
            keep_passwords: self.import_modal.keep_passwords,
        };
        let tokens_dir = self.import_modal.tokens_dir.clone();
        let replace_existing = self.import_modal.replace_existing;
        let backend = self.backend.clone();

        cx.notify();

        enum ImportJobResult {
            OverrideError(String),
            Empty,
            Failed(String),
            Succeeded(ImportSummary),
        }

        cx.spawn_in(window, async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let outcome = run_import_parse_job(raw_text, options, tokens_dir);
                    if let Some(err) = outcome.override_error {
                        return ImportJobResult::OverrideError(err);
                    }
                    if outcome.result.accounts.is_empty() {
                        return ImportJobResult::Empty;
                    }
                    match backend.import_accounts(&outcome.result.accounts, replace_existing) {
                        Ok(sum) => ImportJobResult::Succeeded(sum),
                        Err(e) => ImportJobResult::Failed(e),
                    }
                })
                .await;

            let _ = this.update_in(cx, |view, window, cx| {
                let draft_unchanged = view
                    .import_modal
                    .finish_import(import_gen, captured_draft_gen);
                match result {
                    ImportJobResult::OverrideError(err) => {
                        if draft_unchanged {
                            view.import_modal.override_error = Some(err);
                        }
                        window.push_notification(
                            error_toast("Fix token override error before importing"),
                            cx,
                        );
                    }
                    ImportJobResult::Empty => {
                        window.push_notification(
                            Notification::warning("No valid accounts to import"),
                            cx,
                        );
                    }
                    ImportJobResult::Failed(e) => {
                        window.push_notification(error_toast(format!("Import failed: {e}")), cx);
                    }
                    ImportJobResult::Succeeded(sum) => {
                        if draft_unchanged {
                            view.import_modal.close();
                            view.import_modal.clear();
                            view.set_import_editor_silently(String::new(), window, cx);
                        }
                        view.refresh_from_store(cx);
                        window.push_notification(
                            Notification::success(format!(
                                "Imported {}, replaced {}, skipped {}",
                                sum.imported, sum.replaced, sum.skipped
                            )),
                            cx,
                        );
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use outlook_core::THUNDERBIRD_CLIENT_ID;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn fake_token(tag: &str) -> String {
        format!("M.C501_BAY_TEST_{tag}_{}", "a1b2c3d4e5".repeat(45))
    }

    #[::core::prelude::v1::test]
    fn stale_parse_outcome_is_discarded_when_newer_generation_exists() {
        let mut state = ImportModalState::new(true);

        state.set_raw_text(
            format!(
                "old@outlook.test|pw|{}|{THUNDERBIRD_CLIENT_ID}|a1\n",
                fake_token("old")
            ),
            true,
        );
        let gen1 = state.begin_parse().expect("gen1");
        let raw1 = Arc::clone(&state.raw_text);

        state.set_raw_text(
            format!(
                "new1@outlook.test|pw|{}|{THUNDERBIRD_CLIENT_ID}|n1\n\
                 new2@outlook.test|pw|{}|{THUNDERBIRD_CLIENT_ID}|n2\n",
                fake_token("n1"),
                fake_token("n2")
            ),
            true,
        );
        let gen2 = state.begin_parse().expect("gen2");
        let raw2 = Arc::clone(&state.raw_text);

        assert!(!state.is_generation_current(gen1));
        assert!(state.is_generation_current(gen2));

        // Simulate out-of-order completion: gen2 arrives first, gen1 finishes later.
        let out2 = run_import_parse_job(raw2, ImportParseOptions::default(), None);
        let out1 = run_import_parse_job(raw1, ImportParseOptions::default(), None);

        assert!(state.apply_parse_outcome(gen2, out2));
        assert!(!state.is_parsing);
        assert_eq!(state.preview.accounts.len(), 2);
        assert_eq!(state.preview.accounts[0].email, "new1@outlook.test");

        // Stale gen1 must be rejected and leave gen2 intact.
        assert!(!state.apply_parse_outcome(gen1, out1));
        assert_eq!(state.preview.accounts.len(), 2);
        assert_eq!(state.preview.accounts[0].email, "new1@outlook.test");
    }

    #[::core::prelude::v1::test]
    fn rapid_edits_within_debounce_window_run_only_latest_parse() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .expect("tokio rt");

        let local = tokio::task::LocalSet::new();
        rt.block_on(local.run_until(async {
            let state = std::rc::Rc::new(std::cell::RefCell::new(ImportModalState::new(true)));
            let executed_jobs = Arc::new(AtomicUsize::new(0));
            let mut handles = Vec::new();

            for i in 1..=4usize {
                let raw = format!(
                    "rapid{i}@outlook.test|pw|{}|{THUNDERBIRD_CLIENT_ID}|r{i}\n",
                    fake_token(&format!("r{i}"))
                );
                let (parse_gen, raw_arc) = {
                    let mut guard = state.borrow_mut();
                    guard.set_raw_text(raw, false);
                    let g = guard.begin_parse().expect("parse gen");
                    (g, Arc::clone(&guard.raw_text))
                };

                let state_cl = std::rc::Rc::clone(&state);
                let counter_cl = Arc::clone(&executed_jobs);
                handles.push(tokio::task::spawn_local(async move {
                    tokio::time::sleep(Duration::from_millis(60)).await;
                    let still_current = state_cl.borrow().is_generation_current(parse_gen);
                    if !still_current {
                        return;
                    }
                    counter_cl.fetch_add(1, Ordering::SeqCst);
                    let outcome = tokio::task::spawn_blocking(move || {
                        run_import_parse_job(raw_arc, ImportParseOptions::default(), None)
                    })
                    .await
                    .expect("background parse join");
                    let _ = state_cl
                        .borrow_mut()
                        .apply_parse_outcome(parse_gen, outcome);
                }));
                tokio::time::sleep(Duration::from_millis(10)).await;
            }

            for h in handles {
                h.await.expect("task join");
            }

            assert_eq!(executed_jobs.load(Ordering::SeqCst), 1);
            let guard = state.borrow();
            assert!(!guard.is_parsing);
            assert_eq!(guard.preview.accounts.len(), 1);
            assert_eq!(guard.preview.accounts[0].email, "rapid4@outlook.test");
        }));
    }

    #[::core::prelude::v1::test]
    fn preview_filter_indexes_valid_and_rejected_in_constant_time() {
        let mut state = ImportModalState::new(true);
        state.set_raw_text(
            format!(
                "a@outlook.test|pw|{}|{THUNDERBIRD_CLIENT_ID}|a\n\
                 b@outlook.test\n\
                 bad-email|pw|M.Cshort|{THUNDERBIRD_CLIENT_ID}|x\n",
                fake_token("a")
            ),
            true,
        );
        let parse_gen = state.begin_parse().unwrap();
        let outcome = run_import_parse_job(
            Arc::clone(&state.raw_text),
            ImportParseOptions::default(),
            None,
        );
        assert!(state.apply_parse_outcome(parse_gen, outcome));

        assert_eq!(
            filtered_row_count_for(&state.preview, PreviewFilter::All),
            3
        );
        assert_eq!(
            filtered_row_count_for(&state.preview, PreviewFilter::Valid),
            2
        );
        assert_eq!(
            filtered_row_count_for(&state.preview, PreviewFilter::Rejected),
            1
        );

        assert!(matches!(
            preview_row_at(&state.preview, PreviewFilter::All, 0),
            Some(PreviewRow::Valid(a)) if a.email == "a@outlook.test"
        ));
        assert!(matches!(
            preview_row_at(&state.preview, PreviewFilter::All, 2),
            Some(PreviewRow::Rejected(e)) if e.line == 3
        ));
        assert!(matches!(
            preview_row_at(&state.preview, PreviewFilter::Rejected, 0),
            Some(PreviewRow::Rejected(e)) if e.line == 3
        ));
    }

    #[::core::prelude::v1::test]
    fn paste_masking_hides_raw_editor_while_preserving_original_payload() {
        let mut state = ImportModalState::new(true);
        let tok = fake_token("keep");
        let raw = format!("keep@outlook.test|KeepPass99!|{tok}|{THUNDERBIRD_CLIENT_ID}|k1\n");
        assert!(should_mask_pasted_payload(&raw));

        state.set_raw_text(raw.clone(), true);
        assert!(state.is_masked_summary_visible());
        assert!(!state.show_raw_editor);
        assert_eq!(state.raw_text.as_ref(), raw.as_str());
        assert_eq!(state.masked_summary.non_empty_lines, 1);
        for sample in &state.masked_summary.masked_samples {
            assert!(sample.contains("keep@outlook.test"));
            assert!(!sample.contains("KeepPass99!"));
            assert!(!sample.contains("a1b2c3d4e5"));
        }
    }

    #[::core::prelude::v1::test]
    fn manual_typing_keeps_raw_editor_visible_including_after_clearing_to_empty() {
        let mut state = ImportModalState::new(true);
        assert!(!state.is_masked_summary_visible());

        // First typed character on an empty modal must keep the textarea visible.
        state.set_raw_text("a".to_owned(), false);
        assert!(state.show_raw_editor);
        assert!(!state.is_masked_summary_visible());

        // Deleting all text while editing and typing again must still keep the editor open.
        state.set_raw_text(String::new(), false);
        assert!(!state.is_masked_summary_visible());
        state.set_raw_text("user@outlook.test".to_owned(), false);
        assert!(state.show_raw_editor);
        assert!(!state.is_masked_summary_visible());
    }

    #[::core::prelude::v1::test]
    fn earlier_import_completion_preserves_newer_draft_and_busy_state() {
        let mut state = ImportModalState::new(true);
        state.set_raw_text("first@outlook.test\n".to_owned(), true);
        let (import_gen1, draft_gen1) = state.begin_import().expect("import 1 starts");
        assert!(state.is_importing());
        // Second import cannot start while first is active.
        assert!(state.begin_import().is_none());

        // Clearing draft must not clear active_import_generation.
        state.clear();
        assert!(state.is_importing());
        assert!(state.begin_import().is_none());

        // User prepares a newer draft after clear.
        state.set_raw_text("second@outlook.test\n".to_owned(), true);
        let draft_unchanged = state.finish_import(import_gen1, draft_gen1);
        assert!(!draft_unchanged);
        assert!(!state.is_importing());
        assert_eq!(state.raw_text.as_ref(), "second@outlook.test\n");

        // Matching draft completion returns true.
        let (import_gen2, draft_gen2) = state.begin_import().expect("import 2 starts");
        assert!(state.finish_import(import_gen2, draft_gen2));
        assert!(!state.is_importing());
    }
}
