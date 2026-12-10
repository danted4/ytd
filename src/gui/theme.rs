use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ThemeId {
    Scarlet,
    Phosphor,
    Amber,
    Ice,
    Violet,
}

impl ThemeId {
    pub(super) const ALL: [ThemeId; 5] = [
        ThemeId::Scarlet,
        ThemeId::Phosphor,
        ThemeId::Amber,
        ThemeId::Ice,
        ThemeId::Violet,
    ];

    pub(super) fn from_config(name: Option<&str>) -> Self {
        match name.unwrap_or("") {
            "phosphor" => Self::Phosphor,
            "amber" => Self::Amber,
            "ice" => Self::Ice,
            "violet" => Self::Violet,
            _ => Self::Scarlet,
        }
    }

    pub(super) fn as_str(self) -> &'static str {
        match self {
            Self::Scarlet => "scarlet",
            Self::Phosphor => "phosphor",
            Self::Amber => "amber",
            Self::Ice => "ice",
            Self::Violet => "violet",
        }
    }
}

#[derive(Clone, Copy)]
pub(super) struct Theme {
    pub(super) bg: Color32,
    pub(super) row: Color32,
    pub(super) row_alt: Color32,
    pub(super) fg: Color32,
    pub(super) dim: Color32,
    pub(super) fail: Color32,
}

pub(super) fn theme(id: ThemeId) -> Theme {
    let rgb = Color32::from_rgb;
    match id {
        ThemeId::Scarlet => Theme {
            bg: rgb(10, 6, 8),
            row: rgb(20, 10, 14),
            row_alt: rgb(28, 14, 18),
            fg: rgb(255, 88, 102),
            dim: rgb(176, 52, 64),
            fail: rgb(255, 168, 72),
        },
        ThemeId::Phosphor => Theme {
            bg: rgb(10, 10, 10),
            row: rgb(16, 16, 16),
            row_alt: rgb(22, 22, 22),
            fg: rgb(110, 255, 110),
            dim: rgb(62, 140, 62),
            fail: rgb(255, 90, 90),
        },
        ThemeId::Amber => Theme {
            bg: rgb(12, 9, 4),
            row: rgb(22, 16, 6),
            row_alt: rgb(30, 22, 8),
            fg: rgb(255, 184, 72),
            dim: rgb(168, 112, 32),
            fail: rgb(255, 96, 64),
        },
        ThemeId::Ice => Theme {
            bg: rgb(6, 12, 18),
            row: rgb(10, 20, 30),
            row_alt: rgb(14, 28, 40),
            fg: rgb(140, 220, 255),
            dim: rgb(70, 120, 150),
            fail: rgb(255, 120, 140),
        },
        ThemeId::Violet => Theme {
            bg: rgb(10, 8, 14),
            row: rgb(18, 14, 26),
            row_alt: rgb(26, 20, 36),
            fg: rgb(210, 186, 255),
            dim: rgb(148, 124, 196),
            fail: rgb(255, 140, 96),
        },
    }
}

pub(super) fn mix_rgb(a: Color32, b: Color32, toward_b: f32) -> Color32 {
    let t = toward_b.clamp(0.0, 1.0);
    let blend = |x: u8, y: u8| ((x as f32) * (1.0 - t) + (y as f32) * t).round() as u8;
    Color32::from_rgb(
        blend(a.r(), b.r()),
        blend(a.g(), b.g()),
        blend(a.b(), b.b()),
    )
}

/// Startup tint: clamped, and 100% on Windows (no frost there; torrenter).
/// Only in memory: the tint is not painted off macOS, so config.json is
/// left alone.
pub(super) fn initial_glass_tint(saved: u8) -> u8 {
    let tint = config::normalize_glass_tint(saved);
    if cfg!(windows) {
        config::windows_glass_tint(tint)
    } else {
        tint
    }
}

/// `color` at the glass alpha (macOS), or as is.
pub(super) fn surface(color: Color32, tint: Option<u8>) -> Color32 {
    match tint {
        #[cfg(target_os = "macos")]
        Some(alpha) => crate::glass::tint(color, alpha),
        _ => color,
    }
}

/// Cards, toasts and rows: nearly opaque, so text stays readable over the
/// glass without a wash (torrenter's `card_fill`).
pub(super) fn card_fill(color: Color32) -> Color32 {
    Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), 236)
}

pub(super) fn apply_theme(ctx: &egui::Context, palette: Theme, tint: Option<u8>) {
    let mut visuals = egui::Visuals::dark();
    let glass = |color| surface(color, tint);
    visuals.override_text_color = Some(palette.fg);
    visuals.panel_fill = glass(palette.bg);
    // Tooltips and popups draw with window_fill: keep it solid so they stay
    // readable over the glass. The panels carry the glass.
    visuals.window_fill = palette.bg;
    visuals.extreme_bg_color = glass(palette.row);
    visuals.faint_bg_color = glass(palette.row_alt);
    visuals.widgets.inactive.bg_fill = glass(palette.row);
    visuals.widgets.inactive.weak_bg_fill = glass(palette.row);
    visuals.widgets.hovered.bg_fill = glass(palette.row_alt);
    visuals.widgets.hovered.weak_bg_fill = glass(palette.row_alt);
    visuals.widgets.active.bg_fill = glass(palette.row_alt);
    visuals.widgets.active.weak_bg_fill = glass(palette.row_alt);
    visuals.widgets.open.bg_fill = glass(palette.row_alt);
    visuals.selection.bg_fill =
        Color32::from_rgba_unmultiplied(palette.fg.r(), palette.fg.g(), palette.fg.b(), 40);
    visuals.selection.stroke = Stroke::new(1.0_f32, palette.fg);
    let fg = Stroke::new(1.0_f32, palette.fg);
    let dim = Stroke::new(1.0_f32, palette.dim);
    visuals.widgets.noninteractive.fg_stroke = dim;
    visuals.widgets.noninteractive.bg_stroke = dim;
    visuals.widgets.inactive.fg_stroke = dim;
    visuals.widgets.hovered.fg_stroke = fg;
    visuals.widgets.hovered.bg_stroke = dim;
    visuals.widgets.active.fg_stroke = fg;
    visuals.widgets.open.fg_stroke = fg;
    visuals.window_stroke = dim;
    visuals.interact_cursor = Some(egui::CursorIcon::PointingHand);
    ctx.set_visuals(visuals);
    ctx.style_mut(|style| {
        for font in style.text_styles.values_mut() {
            font.family = FontFamily::Monospace;
        }
        style.spacing.item_spacing = Vec2::new(10.0, 8.0);
        style.spacing.button_padding = Vec2::new(8.0, 3.0);
    });
}

// ------------------------------------------------------- progress loaders

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn theme_names_round_trip() {
        for id in ThemeId::ALL {
            assert_eq!(ThemeId::from_config(Some(id.as_str())), id);
        }
        assert_eq!(ThemeId::from_config(None), ThemeId::Scarlet);
    }
}
