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
    /// Sidebar and table head.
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
    /// The only action color: primary fill and focus ring.
    pub accent: u32,
    pub accent_hover: u32,
    pub accent_active: u32,
    /// Accent used as text or icon.
    pub accent_text: u32,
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
    chrome: 0xF3F4F6,
    surface: 0xF6F7F9,
    raised: 0xFFFFFF,
    control: 0xECEEF2,
    control_hover: 0xE3E6EB,
    control_active: 0xD8DCE3,
    border: 0xE3E5EA,
    control_border: 0x848A95,
    text: 0x1C1E22,
    text_muted: 0x565C67,
    accent: 0x0A66C2,
    accent_hover: 0x0959AA,
    accent_active: 0x084B90,
    accent_text: 0x0A61B8,
    selected: 0xE3EFFC,
    ok: Tone {
        text: 0x136534,
        fill: 0xE1F3E8,
    },
    idle: Tone {
        text: 0x50565F,
        fill: 0xEAECF0,
    },
    busy: Tone {
        text: 0x0B5F73,
        fill: 0xDDF0F5,
    },
    warn: Tone {
        text: 0x854706,
        fill: 0xFCEFD5,
    },
    danger: Tone {
        text: 0xA81F15,
        fill: 0xFDE8E6,
    },
    limited: Tone {
        text: 0x5B2DB5,
        fill: 0xEFE8FC,
    },
    code: Tone {
        text: 0x763B08,
        fill: 0xFDEFC4,
    },
};

pub const DARK: Palette = Palette {
    canvas: 0x1B1C20,
    chrome: 0x222328,
    surface: 0x232429,
    raised: 0x27282E,
    control: 0x2F3137,
    control_hover: 0x383A42,
    control_active: 0x42454E,
    border: 0x34363D,
    control_border: 0x767C88,
    text: 0xECEDEF,
    text_muted: 0xA8ADB7,
    accent: 0x1F6FC5,
    accent_hover: 0x1C66B6,
    accent_active: 0x185A9F,
    accent_text: 0x7FBBF8,
    selected: 0x1E324C,
    ok: Tone {
        text: 0x72D79C,
        fill: 0x16321F,
    },
    idle: Tone {
        text: 0xB9BEC7,
        fill: 0x2F3137,
    },
    busy: Tone {
        text: 0x66D1E6,
        fill: 0x12323A,
    },
    warn: Tone {
        text: 0xF5C268,
        fill: 0x392D15,
    },
    danger: Tone {
        text: 0xFFA097,
        fill: 0x422220,
    },
    limited: Tone {
        text: 0xC6ABFF,
        fill: 0x2D2348,
    },
    code: Tone {
        text: 0xFFD679,
        fill: 0x3A2F12,
    },
};

/// Corner radius of controls; sections and dialogs use [`RADIUS_LG`].
pub const RADIUS: usize = 6;
pub const RADIUS_LG: usize = 10;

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
        ("ring", p.accent),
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
        ("sidebar.background", p.chrome),
        ("tab.foreground", p.text_muted),
        ("tab.active.background", p.canvas),
        ("tab.active.foreground", p.text),
        ("tab_bar.segmented.background", p.control),
        ("list.active.background", p.selected),
        ("list.active.border", p.accent),
        ("list.hover.background", p.control),
        ("table.background", p.canvas),
        ("table.head.background", p.canvas),
        ("table.head.foreground", p.text_muted),
        ("table.row.border", p.border),
        ("table.hover.background", p.surface),
        ("table.active.background", p.selected),
        ("table.active.border", p.accent),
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
                ("focus ring on canvas", p.accent, p.canvas),
                ("focus ring on chrome", p.accent, p.chrome),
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

    #[::core::prelude::v1::test]
    fn theme_configs_parse() {
        for (p, mode) in [(&LIGHT, "light"), (&DARK, "dark")] {
            let theme = config(p, mode);
            assert_eq!(theme.mode.is_dark(), mode == "dark");
            assert_eq!(theme.radius, Some(RADIUS));
        }
    }
}
