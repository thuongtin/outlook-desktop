use gpui_kit::*;

pub const CTX_APP: &str = "OutlookApp";
pub const CTX_COMPOSE: &str = "OutlookCompose";
pub const CTX_PALETTE: &str = "OutlookPalette";
pub const CTX_SEARCH_AC: &str = "OutlookSearchAutocomplete";

actions!(
    outlook_desktop,
    [
        FocusResults,
        MailUp,
        MailDown,
        MailOpen,
        AccountNext,
        AccountPrevious,
        FindMail,
        ToggleCommandPalette,
        FocusSearchOrFilter,
        CheckCurrentAccount,
        DismissOverlay,
        CopyAllMessage,
        OpenReply,
        CloseCompose,
        PaletteSelectUp,
        PaletteSelectDown,
        PaletteConfirm,
        PaletteAcceptSuggestion,
        PaletteClose,
        AutocompleteSelectUp,
        AutocompleteSelectDown,
        AutocompleteAccept,
        AutocompleteConfirm,
        AutocompleteClose,
    ]
);

/// Registers all Outlook Desktop keyboard shortcuts without colliding with gpui-kit or OS defaults.
///
/// Must be called after `gpui_kit::init(cx)` so contextual descendant bindings (`> Input`) take
/// precedence over single-line `Input` movement/tab handlers only while the palette or dropdown is open.
pub fn register_keybindings(cx: &mut App) {
    let mut bindings = vec![
        #[cfg(target_os = "macos")]
        KeyBinding::new("cmd-k", ToggleCommandPalette, None),
        #[cfg(not(target_os = "macos"))]
        KeyBinding::new("ctrl-k", ToggleCommandPalette, None),
        #[cfg(target_os = "macos")]
        KeyBinding::new("cmd-f", FocusSearchOrFilter, None),
        #[cfg(not(target_os = "macos"))]
        KeyBinding::new("ctrl-f", FocusSearchOrFilter, None),
        #[cfg(target_os = "macos")]
        KeyBinding::new("cmd-r", CheckCurrentAccount, None),
        #[cfg(not(target_os = "macos"))]
        KeyBinding::new("ctrl-r", CheckCurrentAccount, None),
        KeyBinding::new("escape", DismissOverlay, Some(CTX_APP)),
        #[cfg(target_os = "macos")]
        KeyBinding::new("cmd-shift-c", CopyAllMessage, Some(CTX_APP)),
        #[cfg(not(target_os = "macos"))]
        KeyBinding::new("ctrl-shift-c", CopyAllMessage, Some(CTX_APP)),
        #[cfg(target_os = "macos")]
        KeyBinding::new("cmd-shift-r", OpenReply, Some(CTX_APP)),
        #[cfg(not(target_os = "macos"))]
        KeyBinding::new("ctrl-shift-r", OpenReply, Some(CTX_APP)),
    ];

    let mail = Some("MailList");
    bindings.extend([
        KeyBinding::new("f6", FocusResults, Some(CTX_APP)),
        KeyBinding::new("up", MailUp, Some("MailResults")),
        KeyBinding::new("down", MailDown, Some("MailResults")),
        KeyBinding::new("enter", MailOpen, Some("MailResults")),
        KeyBinding::new("up", MailUp, mail),
        KeyBinding::new("down", MailDown, mail),
        KeyBinding::new("enter", MailOpen, mail),
        KeyBinding::new("alt-up", AccountPrevious, mail),
        KeyBinding::new("alt-down", AccountNext, mail),
        #[cfg(target_os = "macos")]
        KeyBinding::new("cmd-shift-f", FindMail, mail),
        #[cfg(not(target_os = "macos"))]
        KeyBinding::new("ctrl-shift-f", FindMail, mail),
    ]);

    // Esc inside the reply panel closes it and keeps the draft.
    for ctx in [CTX_COMPOSE, "OutlookCompose > Input"] {
        bindings.push(KeyBinding::new("escape", CloseCompose, Some(ctx)));
    }

    // Command palette keyboard navigation (works both on container and inside focused Input).
    for ctx in [CTX_PALETTE, "OutlookPalette > Input"] {
        bindings.push(KeyBinding::new("up", PaletteSelectUp, Some(ctx)));
        bindings.push(KeyBinding::new("down", PaletteSelectDown, Some(ctx)));
        bindings.push(KeyBinding::new("enter", PaletteConfirm, Some(ctx)));
        bindings.push(KeyBinding::new("tab", PaletteAcceptSuggestion, Some(ctx)));
        bindings.push(KeyBinding::new("escape", PaletteClose, Some(ctx)));
    }

    // Search autocomplete dropdown navigation (only mounted when dropdown is open).
    for ctx in [CTX_SEARCH_AC, "OutlookSearchAutocomplete > Input"] {
        bindings.push(KeyBinding::new("up", AutocompleteSelectUp, Some(ctx)));
        bindings.push(KeyBinding::new("down", AutocompleteSelectDown, Some(ctx)));
        bindings.push(KeyBinding::new("tab", AutocompleteAccept, Some(ctx)));
        bindings.push(KeyBinding::new("enter", AutocompleteConfirm, Some(ctx)));
        bindings.push(KeyBinding::new("escape", AutocompleteClose, Some(ctx)));
    }

    cx.bind_keys(bindings);
    crate::views::accounts_actions::register_keybindings(cx);
    #[cfg(target_os = "macos")]
    crate::app_menu::install(cx);
}

/// Platform-appropriate display label for primary modifier shortcuts.
pub fn primary_mod_label(key: &str) -> String {
    #[cfg(target_os = "macos")]
    {
        format!("⌘{key}")
    }
    #[cfg(not(target_os = "macos"))]
    {
        format!("Ctrl+{key}")
    }
}

/// Pure keyboard list-navigation state machine shared by the command palette and autocomplete dropdown.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct NavListState {
    pub selected_index: usize,
    /// Tracks whether the user explicitly moved selection via keyboard/pointer since the last reset.
    pub explicit_selection: bool,
}

impl NavListState {
    pub fn reset(&mut self) {
        self.selected_index = 0;
        self.explicit_selection = false;
    }

    pub fn clamp(&mut self, len: usize) {
        if len == 0 {
            self.selected_index = 0;
            self.explicit_selection = false;
        } else if self.selected_index >= len {
            self.selected_index = len - 1;
        }
    }

    pub fn move_down(&mut self, len: usize) {
        if len == 0 {
            self.selected_index = 0;
            self.explicit_selection = false;
            return;
        }
        if !self.explicit_selection {
            self.selected_index = 0;
            self.explicit_selection = true;
            return;
        }
        self.selected_index = (self.selected_index + 1) % len;
        self.explicit_selection = true;
    }

    /// Moves down advancing immediately from the currently highlighted index (used by palette where
    /// index 0 is already visually active on open).
    pub fn step_down(&mut self, len: usize) {
        if len == 0 {
            self.selected_index = 0;
            self.explicit_selection = false;
            return;
        }
        self.selected_index = (self.selected_index + 1) % len;
        self.explicit_selection = true;
    }

    pub fn step_up(&mut self, len: usize) {
        if len == 0 {
            self.selected_index = 0;
            self.explicit_selection = false;
            return;
        }
        self.selected_index = if self.selected_index == 0 {
            len - 1
        } else {
            self.selected_index - 1
        };
        self.explicit_selection = true;
    }

    pub fn current(&self, len: usize) -> Option<usize> {
        if len == 0 {
            None
        } else {
            Some(self.selected_index.min(len - 1))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn nav_list_handles_empty_and_single_item() {
        let mut nav = NavListState::default();
        assert_eq!(nav.current(0), None);
        nav.step_down(0);
        nav.step_up(0);
        nav.move_down(0);
        assert_eq!(nav.selected_index, 0);
        assert!(!nav.explicit_selection);

        nav.step_down(1);
        assert_eq!(nav.current(1), Some(0));
        nav.step_up(1);
        assert_eq!(nav.current(1), Some(0));
    }

    #[::core::prelude::v1::test]
    fn nav_list_wraps_and_clamps_correctly() {
        let mut nav = NavListState::default();
        nav.step_down(3);
        assert_eq!(nav.current(3), Some(1));
        nav.step_down(3);
        assert_eq!(nav.current(3), Some(2));
        nav.step_down(3);
        assert_eq!(nav.current(3), Some(0));
        nav.step_up(3);
        assert_eq!(nav.current(3), Some(2));
        assert!(nav.explicit_selection);

        // Shrink list below selected_index
        nav.clamp(2);
        assert_eq!(nav.current(2), Some(1));
        nav.clamp(0);
        assert_eq!(nav.current(0), None);
        assert!(!nav.explicit_selection);
    }

    #[::core::prelude::v1::test]
    fn nav_list_move_down_activates_first_before_advancing() {
        let mut nav = NavListState::default();
        assert!(!nav.explicit_selection);
        nav.move_down(3);
        assert_eq!(nav.selected_index, 0);
        assert!(nav.explicit_selection);
        nav.move_down(3);
        assert_eq!(nav.selected_index, 1);
        nav.reset();
        assert_eq!(nav.selected_index, 0);
        assert!(!nav.explicit_selection);
    }
}
