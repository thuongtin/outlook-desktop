//! Design tokens: the one place colors, radii and the component theme are defined.

use std::rc::Rc;

use gpui_kit::component::{Theme, ThemeConfig};
use gpui_kit::{App, Hsla, rgb};

/// A foreground that carries meaning, with the soft fill it sits on.
#[derive(Clone, Copy)]
pub struct Tone {
    pub text: u32,
    pub fill: u32,
}

/// Colors by role, as 0xRRGGBB.
pub struct Palette {
    /// Window content.
    pub canvas: u32,
    /// Top bar, rail and account columns.
    pub chrome: u32,
    /// Grouped sections, set apart by fill instead of a border.
    pub surface: u32,
    /// Popovers and dialogs.
    pub raised: u32,
    /// Resting fill of secondary controls and neutral pills.
    pub control: u32,
    pub control_hover: u32,
    pub control_active: u32,
    /// Decorative hairline.
    pub border: u32,
    /// Boundary of inputs and switches (3:1 against the background).
    pub control_border: u32,
    pub text: u32,
    pub text_muted: u32,
    /// The only action color: primary fill.
    pub accent: u32,
    pub accent_hover: u32,
    pub accent_active: u32,
    /// Accent used as text or icon.
    pub accent_text: u32,
    /// Focus ring and the outline of a selected row.
    pub ring: u32,
    /// Fill of whatever is selected: nav item, row, segment.
    pub selected: u32,
    pub ok: Tone,
    pub idle: Tone,
    pub busy: Tone,
    pub warn: Tone,
    pub danger: Tone,
    pub limited: Tone,
    /// Verification codes.
    pub code: Tone,
}

pub const LIGHT: Palette = Palette {
    canvas: 0xFFFFFF,
    chrome: 0xF3F6FA,
    surface: 0xECF1F8,
    raised: 0xFFFFFF,
    control: 0xECF1F8,
    control_hover: 0xE0E9F4,
    control_active: 0xD3DFEE,
    border: 0xD6DFEB,
    control_border: 0x77818F,
    text: 0x15243A,
    text_muted: 0x485D76,
    accent: 0x115BBA,
    accent_hover: 0x1A55AD,
    accent_active: 0x174B99,
    accent_text: 0x0B509F,
    ring: 0x115BBA,
    selected: 0xDDEDFE,
    ok: Tone {
        text: 0x0F6B39,
        fill: 0xDDF1E5,
    },
    idle: Tone {
        text: 0x4F5969,
        fill: 0xECF1F8,
    },
    busy: Tone {
        text: 0x0A5D72,
        fill: 0xD8EEF4,
    },
    warn: Tone {
        text: 0x855000,
        fill: 0xFBECD0,
    },
    danger: Tone {
        text: 0xA82016,
        fill: 0xFDE6E4,
    },
    limited: Tone {
        text: 0x5B2FB3,
        fill: 0xEDE6FB,
    },
    code: Tone {
        text: 0x6F3F00,
        fill: 0xFFEDC2,
    },
};

pub const DARK: Palette = Palette {
    canvas: 0x101722,
    chrome: 0x131E2D,
    surface: 0x192636,
    raised: 0x192636,
    control: 0x192636,
    control_hover: 0x22344B,
    control_active: 0x293D55,
    border: 0x2C3B50,
    control_border: 0x7A8FA8,
    text: 0xE8ECF2,
    text_muted: 0xADBED4,
    accent: 0x2467C9,
    accent_hover: 0x1F5CB5,
    accent_active: 0x1B50A0,
    accent_text: 0x91C6FF,
    ring: 0x91C6FF,
    selected: 0x1D3756,
    ok: Tone {
        text: 0x62D39A,
        fill: 0x12301F,
    },
    idle: Tone {
        text: 0xA9B2C0,
        fill: 0x22344B,
    },
    busy: Tone {
        text: 0x63CBE0,
        fill: 0x0F2D36,
    },
    warn: Tone {
        text: 0xF2BD5C,
        fill: 0x33280F,
    },
    danger: Tone {
        text: 0xFF958A,
        fill: 0x3A1E1D,
    },
    limited: Tone {
        text: 0xC2A8FF,
        fill: 0x291F45,
    },
    code: Tone {
        text: 0xFFCF70,
        fill: 0x33290F,
    },
};

/// Corner radius of controls; sections and dialogs use [`RADIUS_LG`].
pub const RADIUS: usize = 7;
pub const RADIUS_LG: usize = 12;

pub fn color(hex: u32) -> Hsla {
    rgb(hex).into()
}

pub fn palette(cx: &App) -> &'static Palette {
    if Theme::global(cx).is_dark() {
        &DARK
    } else {
        &LIGHT
    }
}

/// Registers both palettes with the component theme, so stock buttons, inputs,
/// switches, tabs and tables follow the same tokens in either appearance.
pub fn install(cx: &mut App) {
    let mode = Theme::global(cx).mode;
    let theme = Theme::global_mut(cx);
    theme.light_theme = Rc::new(config(&LIGHT, "light"));
    theme.dark_theme = Rc::new(config(&DARK, "dark"));
    Theme::change(mode, None, cx);
}

fn config(p: &Palette, mode: &str) -> ThemeConfig {
    let hex = |value: u32| format!("#{value:06X}");
    let entries: &[(&str, u32)] = &[
        ("background", p.canvas),
        ("foreground", p.text),
        ("border", p.border),
        ("input.border", p.control_border),
        ("ring", p.ring),
        ("caret", p.text),
        ("selection.background", p.selected),
        ("link", p.accent_text),
        ("muted.background", p.control),
        ("muted.foreground", p.text_muted),
        ("accent.background", p.control_hover),
        ("accent.foreground", p.text),
        ("primary.background", p.accent),
        ("primary.hover.background", p.accent_hover),
        ("primary.active.background", p.accent_active),
        ("primary.foreground", 0xFFFFFF),
        // A button with no variant is the outlined one: canvas fill inside an
        // `input.border` outline, so it stands off both canvas and surface.
        // Use it for buttons that sit on a filled group, where the grey
        // secondary fill would vanish.
        ("button.background", p.canvas),
        ("button.hover.background", p.control_hover),
        ("button.active.background", p.control_active),
        ("button.foreground", p.text),
        ("secondary.background", p.control),
        ("secondary.hover.background", p.control_hover),
        ("secondary.active.background", p.control_active),
        ("secondary.foreground", p.text),
        ("danger.background", p.danger.text),
        ("button.danger.background", p.danger.fill),
        ("button.danger.foreground", p.danger.text),
        ("popover.background", p.raised),
        ("popover.foreground", p.text),
        ("switch.background", p.control_border),
        ("switch.thumb.background", 0xFFFFFF),
        ("tab.foreground", p.text_muted),
        ("tab.active.background", p.canvas),
        ("tab.active.foreground", p.text),
        ("tab_bar.segmented.background", p.control),
        ("list.active.background", p.selected),
        ("list.active.border", p.ring),
        ("list.hover.background", p.control),
    ];
    let colors: serde_json::Map<String, serde_json::Value> = entries
        .iter()
        .map(|(key, value)| ((*key).to_owned(), hex(*value).into()))
        .collect();
    let value = serde_json::json!({
        "name": format!("outlook-{mode}"),
        "mode": mode,
        "radius": RADIUS,
        "radius.lg": RADIUS_LG,
        "colors": colors,
    });
    serde_json::from_value(value).expect("built-in theme tokens must parse")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn luminance(hex: u32) -> f64 {
        let channel = |shift: u32| {
            let c = f64::from((hex >> shift) & 0xFF) / 255.0;
            if c <= 0.04045 {
                c / 12.92
            } else {
                ((c + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * channel(16) + 0.7152 * channel(8) + 0.0722 * channel(0)
    }

    fn contrast(a: u32, b: u32) -> f64 {
        let (x, y) = (luminance(a), luminance(b));
        (x.max(y) + 0.05) / (x.min(y) + 0.05)
    }

    /// Prints the measured ratios with `--nocapture`; fails below WCAG AA.
    #[::core::prelude::v1::test]
    fn palettes_meet_wcag_aa() {
        for (mode, p) in [("light", &LIGHT), ("dark", &DARK)] {
            let mut text = vec![
                ("white on accent", 0xFFFFFF, p.accent),
                ("white on accent hover", 0xFFFFFF, p.accent_hover),
                ("accent text on canvas", p.accent_text, p.canvas),
                ("accent text on selected", p.accent_text, p.selected),
            ];
            for (name, bg) in [
                ("canvas", p.canvas),
                ("chrome", p.chrome),
                ("surface", p.surface),
                ("control", p.control),
                ("selected", p.selected),
            ] {
                text.push((name, p.text, bg));
                text.push((name, p.text_muted, bg));
            }
            for tone in [p.ok, p.idle, p.busy, p.warn, p.danger, p.limited, p.code] {
                text.push(("tone on fill", tone.text, tone.fill));
                text.push(("tone on canvas", tone.text, p.canvas));
                text.push(("tone on chrome", tone.text, p.chrome));
            }
            let boundaries = [
                ("control border on canvas", p.control_border, p.canvas),
                ("control border on surface", p.control_border, p.surface),
                ("focus ring on canvas", p.ring, p.canvas),
                ("focus ring on chrome", p.ring, p.chrome),
                ("focus ring on selected", p.ring, p.selected),
                ("focus ring on surface", p.ring, p.surface),
            ];
            for (name, fg, bg, min) in text
                .into_iter()
                .map(|(n, f, b)| (n, f, b, 4.5))
                .chain(boundaries.into_iter().map(|(n, f, b)| (n, f, b, 3.0)))
            {
                let ratio = contrast(fg, bg);
                println!("{mode} {name} #{fg:06X}/#{bg:06X} = {ratio:.2}");
                assert!(ratio >= min, "{mode} {name}: {ratio:.2} < {min}");
            }
        }
    }

    /// The outlined button must be readable and keep its outline visible on
    /// every fill a nested group can have, at rest and while pointed at.
    #[::core::prelude::v1::test]
    fn outlined_buttons_stand_off_every_group_fill() {
        for (mode, p) in [("light", &LIGHT), ("dark", &DARK)] {
            for fill in [p.canvas, p.control_hover, p.control_active] {
                let ratio = contrast(p.text, fill);
                assert!(ratio >= 4.5, "{mode} label on #{fill:06X}: {ratio:.2}");
            }
            for group in [p.canvas, p.surface] {
                let ratio = contrast(p.control_border, group);
                assert!(ratio >= 3.0, "{mode} outline on #{group:06X}: {ratio:.2}");
            }
        }
    }

    #[::core::prelude::v1::test]
    fn theme_configs_parse() {
        for (p, mode) in [(&LIGHT, "light"), (&DARK, "dark")] {
            let theme = config(p, mode);
            assert_eq!(theme.mode.is_dark(), mode == "dark");
            assert_eq!(theme.radius, Some(RADIUS));
        }
    }
}
