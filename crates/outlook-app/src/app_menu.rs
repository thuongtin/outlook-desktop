//! Quitting on macOS. AppKit only quits on `Cmd+Q` if something in the app asks
//! it to, so the shortcut, the action and the menu item are all declared here.

use gpui_kit::*;

actions!(outlook_desktop, [Quit]);

/// Binds `Cmd+Q` everywhere and installs the app menu.
pub fn install(cx: &mut App) {
    cx.bind_keys([KeyBinding::new("cmd-q", Quit, None)]);
    cx.on_action(|_: &Quit, cx| cx.quit());
    // After the binding: the menu reads its shortcut from the keymap.
    cx.set_menus([Menu {
        name: "Outlook Desktop".into(),
        items: vec![MenuItem::action("Quit Outlook Desktop", Quit)],
        disabled: false,
    }]);
}
