use super::*;

/// `None` draws the sliding indeterminate segment.
pub(super) fn bar_fraction(status: &str, downloaded: u64, total: u64) -> Option<f32> {
    // No size yet (a trim, or the moment before the first progress line):
    // slide instead of sitting at 0%.
    if progress::is_indeterminate(status) || total == 0 {
        return None;
    }
    Some((downloaded as f32 / total as f32).clamp(0.0, 1.0))
}

pub(super) fn snapshot_fraction(snapshot: &JobSnapshot) -> Option<f32> {
    bar_fraction(
        &snapshot.status(),
        snapshot.downloaded.load(Ordering::Relaxed),
        snapshot.total.load(Ordering::Relaxed),
    )
    .map(|fraction| snapshot.steady_fraction(fraction))
}

/// A lean single-stroke tick (no box).
pub(super) fn tick(ui: &mut egui::Ui, color: Color32) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(egui::vec2(20.0, 26.0), Sense::hover());
    let c = rect.center();
    ui.painter().add(egui::Shape::line(
        vec![
            c + egui::vec2(-5.0, 0.5),
            c + egui::vec2(-1.5, 4.0),
            c + egui::vec2(5.5, -4.0),
        ],
        Stroke::new(1.4_f32, color),
    ));
    response
}

/// torrenter's settings cog: a ring with six teeth, lit when open or hovered.
pub(super) fn settings_cog(ui: &mut egui::Ui, palette: Theme, active: bool) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(egui::vec2(28.0, 28.0), Sense::click());
    let color = if active || response.hovered() {
        palette.fg
    } else {
        palette.dim
    };
    let painter = ui.painter();
    paint_brush_stroke(painter, rect.shrink(1.5));
    let stroke = Stroke::new(1.3_f32, color);
    let c = rect.center();
    painter.circle_stroke(c, 4.8, stroke);
    painter.circle_filled(c, 1.6, color);
    for step in 0..6 {
        let rad = (step as f32 * 60.0).to_radians();
        let dir = egui::vec2(rad.cos(), rad.sin());
        painter.line_segment([c + dir * 6.2, c + dir * 8.4], stroke);
    }
    response
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text("settings")
}

/// torrenter's labelled switch: dim label, 32x16 pill, knob right when on.
pub(super) fn labeled_switch(
    ui: &mut egui::Ui,
    label: &str,
    on: bool,
    palette: Theme,
) -> egui::Response {
    let galley = ui.painter().layout_no_wrap(
        label.into(),
        egui::FontId::new(12.0, FontFamily::Monospace),
        palette.dim,
    );
    let (track_w, track_h, gap) = (32.0_f32, 16.0_f32, 12.0_f32);
    let size = egui::vec2(galley.size().x + gap + track_w, 26.0);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    let painter = ui.painter();
    let text_pos = egui::pos2(rect.left(), rect.center().y - galley.size().y / 2.0);
    painter.galley(text_pos, galley, palette.dim);
    let track = egui::Rect::from_center_size(
        egui::pos2(rect.right() - track_w / 2.0, rect.center().y),
        egui::vec2(track_w, track_h),
    );
    let rounding = track_h / 2.0;
    if on {
        painter.rect_filled(track, rounding, palette.fg);
    }
    painter.rect_stroke(
        track,
        rounding,
        Stroke::new(1.0_f32, if on { palette.fg } else { palette.dim }),
        egui::StrokeKind::Inside,
    );
    let knob_r = 5.0_f32;
    let knob_x = if on {
        track.right() - 2.5 - knob_r
    } else {
        track.left() + 2.5 + knob_r
    };
    painter.circle_filled(
        egui::pos2(knob_x, track.center().y),
        knob_r,
        if on { palette.bg } else { palette.dim },
    );
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// torrenter's theme picker: a 16 px swatch of the theme colour, outlined
/// when selected, named on hover.
pub(super) fn theme_swatch(
    ui: &mut egui::Ui,
    fill: Color32,
    selected: bool,
    name: &str,
) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(egui::vec2(16.0, 16.0), Sense::click());
    let painter = ui.painter();
    painter.rect_filled(rect, 2.0, fill);
    if selected {
        painter.rect_stroke(
            rect.expand(2.0),
            2.0,
            Stroke::new(1.2_f32, fill),
            egui::StrokeKind::Outside,
        );
    }
    response
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(format!("theme: {name}"))
}

pub(super) fn indeterminate_offset(time: f32, span: f32) -> f32 {
    let travel = (1.0 - span).max(0.0);
    let cycle = (time * INDETERMINATE_HZ).rem_euclid(1.0);
    let ping = 0.5 - 0.5 * (cycle * std::f32::consts::TAU).cos();
    ping * travel
}

/// torrenter's 8 px bar: a filled share, or a segment that slides back and
/// forth while the total is unknown.
pub(super) fn paint_progress(
    ui: &mut egui::Ui,
    accent: Color32,
    track: Color32,
    fraction: Option<f32>,
    width: Option<f32>,
) {
    let track_w = width.unwrap_or_else(|| ui.available_width()).max(1.0);
    let (rect, _) = ui.allocate_exact_size(egui::vec2(track_w, 8.0), Sense::hover());
    ui.painter().rect_filled(rect, 2.0, track);
    let fill = if let Some(fraction) = fraction {
        let mut fill = rect;
        fill.set_width(rect.width() * fraction);
        fill
    } else {
        ui.ctx().request_repaint_after(SLIDER_REPAINT);
        let t = ui.input(|input| input.time) as f32;
        let span = (32.0 / rect.width()).clamp(0.2, INDETERMINATE_SPAN);
        let mut fill = rect;
        fill.min.x += rect.width() * indeterminate_offset(t, span);
        fill.set_width(rect.width() * span);
        fill
    };
    if fill.width() > 0.5 {
        ui.painter().rect_filled(fill, 2.0, accent);
    }
}

pub(super) fn glass_text_wash() -> Color32 {
    Color32::from_rgba_unmultiplied(16, 14, 16, 110)
}

/// A dark highlighter smear behind text drawn straight on the window glass,
/// so it stays readable over a light wallpaper. macOS only.
pub(super) fn paint_brush_stroke(painter: &egui::Painter, rect: egui::Rect) {
    if !cfg!(target_os = "macos") {
        return;
    }
    if rect.width() < 0.5 || rect.height() < 0.5 {
        return;
    }
    let smear = rect.expand2(egui::vec2(5.0, 2.5));
    let radius = (smear.height() * 0.5).max(4.0);
    painter.rect_filled(smear, radius, glass_text_wash());
}

pub(super) fn paint_washed_galley(
    painter: &egui::Painter,
    pos: egui::Pos2,
    galley: Arc<egui::Galley>,
    color: Color32,
) {
    paint_brush_stroke(
        painter,
        egui::Rect::from_min_size(pos, galley.size()).expand2(egui::vec2(4.0, 2.0)),
    );
    painter.galley(pos, galley, color);
}

/// One line, cut with "…" to the room left.
pub(super) fn glass_text(
    ui: &mut egui::Ui,
    text: impl Into<String>,
    size: f32,
    color: Color32,
    sense: Sense,
) -> egui::Response {
    layout_glass_text(ui, text, size, color, sense, false)
}

/// Wrapping text with the glass wash.
pub(super) fn glass_label(
    ui: &mut egui::Ui,
    text: impl Into<String>,
    size: f32,
    color: Color32,
) -> egui::Response {
    layout_glass_text(ui, text, size, color, Sense::hover(), true)
}

pub(super) fn layout_glass_text(
    ui: &mut egui::Ui,
    text: impl Into<String>,
    size: f32,
    color: Color32,
    sense: Sense,
    wrap: bool,
) -> egui::Response {
    let pad = if cfg!(target_os = "macos") {
        egui::vec2(6.0, 4.0)
    } else {
        egui::vec2(0.0, 0.0)
    };
    let width = (ui.available_width() - pad.x).max(1.0);
    let format = egui::TextFormat::simple(FontId::new(size, FontFamily::Monospace), color);
    let mut job = egui::text::LayoutJob::single_section(text.into(), format);
    job.wrap = if wrap {
        egui::text::TextWrapping::wrap_at_width(width)
    } else {
        egui::text::TextWrapping::truncate_at_width(width)
    };
    let galley = ui.painter().layout_job(job);
    let (rect, response) = ui.allocate_exact_size(galley.size() + pad, sense);
    let pos = egui::pos2(
        rect.left() + pad.x * 0.5,
        rect.center().y - galley.size().y * 0.5,
    );
    paint_washed_galley(ui.painter(), pos, galley, color);
    response
}

/// The release page of the running version.
pub(super) fn release_url() -> String {
    format!(
        "https://github.com/{}/releases/tag/v{}",
        crate::update::REPO,
        crate::VERSION
    )
}

/// The owner's GitHub profile, and the owner's name.
pub(super) fn owner_profile() -> (&'static str, String) {
    let owner = crate::update::REPO
        .split_once('/')
        .map_or(crate::update::REPO, |(owner, _)| owner);
    (owner, format!("https://github.com/{owner}"))
}

/// The header: "ytd" as the wordmark, then "v1.2.3 · by danted4" small and
/// dim, centred on it vertically, under one wash. "ytd" goes back to the
/// downloads (true when clicked); the version opens its GitHub release and
/// the owner opens their GitHub profile. " · by " is not a link.
pub(super) fn title_lockup(ui: &mut egui::Ui, palette: Theme) -> bool {
    let name = crate::update::REPO
        .rsplit_once('/')
        .map_or(crate::update::REPO, |(_, name)| name);
    let (owner, profile) = owner_profile();
    let release = release_url();
    let version = format!("v{}", crate::VERSION);
    let small = FontId::new(11.0, FontFamily::Monospace);
    let lay = |text: String, font: FontId| {
        ui.painter()
            .layout_no_wrap(text, font, Color32::PLACEHOLDER)
    };
    let word = lay(name.to_owned(), FontId::new(24.0, FontFamily::Monospace));
    let ver = lay(version.clone(), small.clone());
    let by = lay(" · by ".to_owned(), small.clone());
    let own = lay(owner.to_owned(), small);
    let gap = 8.0_f32;
    let pad = if cfg!(target_os = "macos") {
        egui::vec2(8.0, 4.0)
    } else {
        egui::vec2(0.0, 0.0)
    };
    let line_w = ver.size().x + by.size().x + own.size().x;
    let line_h = ver.size().y;
    let inner = egui::vec2(word.size().x + gap + line_w, word.size().y.max(line_h));
    // Take the row height the 20 pt title had, so the rows below stay where
    // they were; the 24 pt wordmark is centred in it and overhangs by 2 pt.
    let row_h = ui
        .fonts(|fonts| fonts.row_height(&FontId::new(20.0, FontFamily::Monospace)))
        .min(inner.y);
    let (rect, _) = ui.allocate_exact_size(egui::vec2(inner.x, row_h) + pad, Sense::hover());
    let inner_rect = egui::Rect::from_center_size(rect.center(), inner);
    let mid = inner_rect.center().y;
    let word_rect = egui::Rect::from_min_size(
        egui::pos2(inner_rect.left(), mid - word.size().y * 0.5),
        word.size(),
    );
    let line_top = mid - line_h * 0.5;
    let ver_rect =
        egui::Rect::from_min_size(egui::pos2(word_rect.right() + gap, line_top), ver.size());
    let by_pos = egui::pos2(ver_rect.right(), line_top);
    let own_rect =
        egui::Rect::from_min_size(egui::pos2(by_pos.x + by.size().x, line_top), own.size());

    let id = ui.id().with("title");
    let home = click_cursor(ui.interact(word_rect, id.with("home"), Sense::click()))
        .on_hover_text("downloads");
    home.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, "downloads"));
    let link = |ui: &mut egui::Ui, rect: egui::Rect, key: &str, label: &str, url: &str| {
        // A little taller than the text so the small line is easy to hit.
        let hit = rect.expand2(egui::vec2(0.0, 3.0));
        let response =
            click_cursor(ui.interact(hit, id.with(key), Sense::click())).on_hover_text(url);
        response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Link, true, label));
        if response.clicked() {
            ui.ctx().open_url(egui::OpenUrl::new_tab(url));
        }
        response.hovered() || response.has_focus()
    };
    let ver_lit = link(ui, ver_rect, "release", &version, &release);
    let own_lit = link(ui, own_rect, "profile", owner, &profile);
    let tone = |lit: bool| if lit { palette.fg } else { palette.dim };

    let painter = ui.painter();
    paint_brush_stroke(painter, inner_rect);
    if home.has_focus() {
        // Already in the theme colour, so keyboard focus gets a ring.
        painter.rect_stroke(
            word_rect.expand(2.0),
            4.0,
            Stroke::new(1.0_f32, palette.fg),
            egui::StrokeKind::Outside,
        );
    }
    painter.galley(word_rect.min, word, palette.fg);
    painter.galley(ver_rect.min, ver, tone(ver_lit));
    painter.galley(by_pos, by, palette.dim);
    painter.galley(own_rect.min, own, tone(own_lit));
    home.clicked()
}

// --------------------------------------------- settings layout (torrenter)

/// A text field's border: dim, lit on hover or focus, never growing.
pub(super) fn bordered_field(ui: &mut egui::Ui, palette: Theme) {
    let dim = Stroke::new(1.0_f32, palette.dim);
    let lit = Stroke::new(1.0_f32, palette.fg);
    let widgets = &mut ui.visuals_mut().widgets;
    widgets.inactive.bg_stroke = dim;
    widgets.hovered.bg_stroke = lit;
    widgets.active.bg_stroke = lit;
    widgets.open.bg_stroke = lit;
    widgets.hovered.expansion = 0.0;
    widgets.active.expansion = 0.0;
    widgets.open.expansion = 0.0;
}

/// ytd's Discord server: a permanent invite anyone can open, at #welcome.
pub(super) const DISCORD_URL: &str = "https://discord.gg/m2DGuDDx3b";

/// The footer marks as white alpha masks, tinted when painted.
pub(super) struct BrandMarks {
    /// Their side in physical pixels: redrawn when the scale changes.
    pub(super) px: u32,
    pub(super) github: egui::TextureHandle,
    pub(super) discord: egui::TextureHandle,
}

impl BrandMarks {
    pub(super) fn new(ctx: &egui::Context, px: u32) -> Self {
        let texture = |name: &str, path: &str| {
            let rgba: Vec<u8> = crate::brand_icons::mask(path, px)
                .into_iter()
                .flat_map(|alpha| [255, 255, 255, alpha])
                .collect();
            let image = egui::ColorImage::from_rgba_unmultiplied([px as usize, px as usize], &rgba);
            ctx.load_texture(name, image, egui::TextureOptions::LINEAR)
        };
        Self {
            px,
            github: texture("footer-github", crate::brand_icons::GITHUB),
            discord: texture("footer-discord", crate::brand_icons::DISCORD),
        }
    }
}

/// A mark and its name that open `url`: dim, and lit with a faint plate
/// on hover.
pub(super) fn footer_link(
    ui: &mut egui::Ui,
    palette: Theme,
    mark: &egui::TextureHandle,
    label: &str,
    url: &str,
) -> egui::Response {
    pub(super) const PAD: egui::Vec2 = egui::vec2(6.0, 3.0);
    pub(super) const GAP: f32 = 5.0;
    let galley = ui.painter().layout_no_wrap(
        label.to_string(),
        FontId::new(11.0, FontFamily::Monospace),
        Color32::PLACEHOLDER,
    );
    let size = egui::vec2(
        FOOTER_MARK + GAP + galley.size().x,
        FOOTER_MARK.max(galley.size().y),
    ) + PAD * 2.0;
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    // Lit for the pointer and for keyboard focus (Tab, then Enter opens).
    let hovered = response.hovered() || response.has_focus();
    let color = if hovered { palette.fg } else { palette.dim };
    let painter = ui.painter();
    // One wash behind the mark and its name (readable on glass), lit with a
    // border on hover. The wash grows 5 x 2.5 pt past the rect it gets, so
    // give it the link shrunk by that: neighbouring washes do not overlap.
    paint_brush_stroke(painter, rect.shrink2(egui::vec2(5.0, 2.5)));
    if hovered {
        painter.rect(
            rect,
            4,
            card_fill(palette.row),
            Stroke::new(1.0_f32, color),
            egui::StrokeKind::Inside,
        );
    }
    // The texture's own pixel size, on the pixel grid: one texel per
    // physical pixel, so the mark stays sharp at 1x and fractional scales.
    let side = mark.size()[0] as f32 / ui.ctx().pixels_per_point();
    let mark_rect = egui::Rect::from_min_size(
        egui::pos2(rect.left() + PAD.x, rect.center().y - side / 2.0)
            .round_to_pixels(painter.pixels_per_point()),
        egui::vec2(side, side),
    );
    painter.image(
        mark.id(),
        mark_rect,
        egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
        color,
    );
    let text_pos = egui::pos2(
        mark_rect.right() + GAP,
        rect.center().y - galley.size().y / 2.0,
    );
    painter.galley(text_pos, galley, color);
    let response = click_cursor(response).on_hover_text(url);
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Link, true, label));
    if response.clicked() {
        ui.ctx().open_url(egui::OpenUrl::new_tab(url));
    }
    response
}

pub(super) fn click_cursor(response: egui::Response) -> egui::Response {
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

pub(super) fn click_text(
    ui: &mut egui::Ui,
    text: impl Into<String>,
    size: f32,
    color: Color32,
) -> egui::Response {
    click_cursor(glass_text(ui, text, size, color, Sense::click()))
}

/// Keep both ends of a long path: `/Users/me/Dow…/ytd`.
pub(super) fn truncate_middle(value: &str, max: usize) -> String {
    let chars: Vec<char> = value.chars().collect();
    if chars.len() <= max {
        return value.to_string();
    }
    if max <= 1 {
        return "…".into();
    }
    let keep = max - 1;
    let left = keep / 2;
    let right = keep - left;
    format!(
        "{}…{}",
        chars[..left].iter().collect::<String>(),
        chars[chars.len() - right..].iter().collect::<String>()
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fractions() {
        assert_eq!(bar_fraction(progress::DOWNLOADING, 50, 100), Some(0.5));
        assert_eq!(
            bar_fraction(progress::DOWNLOADING, 0, 0),
            None,
            "no size yet slides instead of sitting at 0%"
        );
        assert_eq!(bar_fraction(progress::MERGING, 50, 100), None);
        assert_eq!(
            bar_fraction(progress::DOWNLOADING, 10, 0),
            None,
            "unknown total slides"
        );
        assert_eq!(bar_fraction(progress::DOWNLOADING, 200, 100), Some(1.0));
    }

    #[test]
    fn indeterminate_segment_stays_on_the_track() {
        for step in 0..100 {
            let offset = indeterminate_offset(step as f32 * 0.1, 0.28);
            assert!((0.0..=0.72 + f32::EPSILON).contains(&offset));
        }
    }

    #[test]
    fn header_links_point_at_the_release_and_the_owner() {
        assert_eq!(
            release_url(),
            format!(
                "https://github.com/danted4/ytd/releases/tag/v{}",
                crate::VERSION
            )
        );
        assert_eq!(
            owner_profile(),
            ("danted4", "https://github.com/danted4".to_owned())
        );
    }

    #[test]
    fn middle_truncation_keeps_ends() {
        assert_eq!(truncate_middle("short", 16), "short");
        let value = truncate_middle("/Users/me/Downloads/ytd/very-long-name", 16);
        assert_eq!(value.chars().count(), 16);
        assert!(value.starts_with("/Users/"));
        assert!(value.ends_with("ong-name"), "{value}");
        assert!(value.contains('…'));
        assert_eq!(truncate_middle("abc", 1), "…");
    }
}
