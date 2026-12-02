//! Maps `design/tokens.json` onto egui visuals (light + dark), so the native
//! app and the UI kit share one palette. Values are copied from the tokens;
//! `tokens_match_design_file` keeps them in sync.

use eframe::egui::{self, Color32, CornerRadius, Stroke, Visuals};

/// Semantic colours for one theme.
#[derive(Debug, Clone, Copy)]
pub struct Palette {
    /// App background.
    pub bg: Color32,
    /// Cards.
    pub surface: Color32,
    /// Secondary surface.
    pub surface2: Color32,
    /// Borders.
    pub border: Color32,
    /// Body text.
    pub text: Color32,
    /// Secondary text.
    pub muted: Color32,
    /// Brand / primary.
    pub brand: Color32,
    /// Text on brand.
    pub on_brand: Color32,
    /// Protected / OK.
    pub ok: Color32,
    /// Warning.
    pub warn: Color32,
    /// Danger.
    pub danger: Color32,
}

const fn hex(rgb: u32) -> Color32 {
    Color32::from_rgb(
        ((rgb >> 16) & 0xFF) as u8,
        ((rgb >> 8) & 0xFF) as u8,
        (rgb & 0xFF) as u8,
    )
}

/// Light palette (tokens.json → color.light).
pub const LIGHT: Palette = Palette {
    bg: hex(0xF4F6FA),
    surface: hex(0xFFFFFF),
    surface2: hex(0xEEF1F7),
    border: hex(0xD9DFEA),
    text: hex(0x0F1726),
    muted: hex(0x55627A),
    brand: hex(0x1858D6),
    on_brand: hex(0xFFFFFF),
    ok: hex(0x12805C),
    warn: hex(0xA86200),
    danger: hex(0xC42B32),
};

/// Dark palette (tokens.json → color.dark).
pub const DARK: Palette = Palette {
    bg: hex(0x0B1020),
    surface: hex(0x141B2D),
    surface2: hex(0x1C2540),
    border: hex(0x2A3555),
    text: hex(0xE8EDF7),
    muted: hex(0x9AA6BF),
    brand: hex(0x5B8CFF),
    on_brand: hex(0x0B1020),
    ok: hex(0x3CCB97),
    warn: hex(0xF2B544),
    danger: hex(0xFF6B70),
};

/// Palette for the theme egui is currently using.
pub fn palette(ctx: &egui::Context) -> Palette {
    if ctx.style().visuals.dark_mode {
        DARK
    } else {
        LIGHT
    }
}

fn visuals(p: Palette, dark: bool) -> Visuals {
    let mut v = if dark {
        Visuals::dark()
    } else {
        Visuals::light()
    };
    v.panel_fill = p.bg;
    v.window_fill = p.surface;
    v.extreme_bg_color = p.surface2;
    v.faint_bg_color = p.surface2;
    v.override_text_color = Some(p.text);
    v.hyperlink_color = p.brand;
    v.selection.bg_fill = p.brand;
    v.selection.stroke = Stroke::new(1.0_f32, p.on_brand);
    v.window_stroke = Stroke::new(1.0_f32, p.border);
    let r = CornerRadius::same(10);
    for w in [
        &mut v.widgets.inactive,
        &mut v.widgets.hovered,
        &mut v.widgets.active,
        &mut v.widgets.open,
    ] {
        w.corner_radius = r;
    }
    v.widgets.inactive.weak_bg_fill = p.surface2;
    v.widgets.inactive.bg_fill = p.surface2;
    v.widgets.inactive.bg_stroke = Stroke::NONE;
    v.widgets.hovered.weak_bg_fill = p.border;
    v.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, p.border);
    v.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, p.border);
    v.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, p.text);
    v
}

/// Install both themes; `pref` = system / light / dark.
pub fn install(ctx: &egui::Context, pref: egui::ThemePreference) {
    ctx.set_visuals_of(egui::Theme::Light, visuals(LIGHT, false));
    ctx.set_visuals_of(egui::Theme::Dark, visuals(DARK, true));
    ctx.options_mut(|o| o.theme_preference = pref);
    ctx.style_mut(|s| {
        s.spacing.item_spacing = egui::vec2(10.0, 10.0);
        s.spacing.button_padding = egui::vec2(16.0, 8.0);
        s.text_styles
            .insert(egui::TextStyle::Body, egui::FontId::proportional(15.0));
        s.text_styles
            .insert(egui::TextStyle::Button, egui::FontId::proportional(15.0));
        s.text_styles
            .insert(egui::TextStyle::Heading, egui::FontId::proportional(24.0));
        s.text_styles
            .insert(egui::TextStyle::Small, egui::FontId::proportional(13.0));
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokens_match_design_file() {
        let json = include_str!("../../../design/tokens.json");
        let get = |mode: &str, key: &str| -> Color32 {
            let section = json.split(&format!("\"{mode}\": {{")).nth(1).unwrap();
            let v = section.split(&format!("\"{key}\": \"#")).nth(1).unwrap();
            hex(u32::from_str_radix(&v[..6], 16).unwrap())
        };
        for (mode, p) in [("light", LIGHT), ("dark", DARK)] {
            assert_eq!(p.bg, get(mode, "bg"));
            assert_eq!(p.surface, get(mode, "surface"));
            assert_eq!(p.text, get(mode, "text"));
            assert_eq!(p.muted, get(mode, "text-muted"));
            assert_eq!(p.brand, get(mode, "brand"));
            assert_eq!(p.ok, get(mode, "protected"));
            assert_eq!(p.warn, get(mode, "warning"));
            assert_eq!(p.danger, get(mode, "danger"));
        }
    }
}
