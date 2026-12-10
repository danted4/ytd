use super::*;

/// One line of the updates tab's tool list.
pub(super) struct ToolRow {
    pub(super) key: &'static str,
    pub(super) version: String,
    location: String,
}

/// Settings categories, listed in the sidebar (torrenter).
#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum SettingsTab {
    #[default]
    Appearance,
    Downloads,
    SignIn,
    Updates,
}

impl SettingsTab {
    pub(super) const ALL: [SettingsTab; 4] = [
        SettingsTab::Appearance,
        SettingsTab::Downloads,
        SettingsTab::SignIn,
        SettingsTab::Updates,
    ];

    pub(super) fn label(self) -> &'static str {
        match self {
            SettingsTab::Appearance => "appearance",
            SettingsTab::Downloads => "downloads",
            SettingsTab::SignIn => "YouTube sign-in",
            SettingsTab::Updates => "updates",
        }
    }
}

/// Sidebar width, the gap between cards, and the control boxes on the right
/// of a setting tile (theme and tint share one so they line up).
const SIDEBAR_W: f32 = 190.0;
const CARD_GAP: f32 = 10.0;
const APPEARANCE_CONTROL_W: f32 = 260.0;
const SWITCH_CONTROL_W: f32 = 40.0;
const MENU_INSET: f32 = 20.0;

/// "← name" then a hairline: the first line of an inner page. True when the
/// arrow or the name is clicked (back to the downloads).
fn page_bar(ui: &mut egui::Ui, palette: Theme, name: &str) -> bool {
    let mut back = false;
    ui.allocate_ui_with_layout(
        egui::vec2(ui.available_width(), 28.0),
        egui::Layout::left_to_right(egui::Align::Center),
        |ui| {
            let (rect, arrow) = ui.allocate_exact_size(egui::vec2(28.0, 28.0), Sense::click());
            let arrow = click_cursor(arrow);
            let lit = arrow.hovered();
            let painter = ui.painter();
            paint_brush_stroke(painter, rect.shrink(1.5));
            let stroke = Stroke::new(1.3_f32, if lit { palette.fg } else { palette.dim });
            let c = rect.center();
            painter.line_segment(
                [c + egui::vec2(6.0, 0.0), c + egui::vec2(-6.0, 0.0)],
                stroke,
            );
            painter.line_segment(
                [c + egui::vec2(-6.0, 0.0), c + egui::vec2(-1.5, -4.5)],
                stroke,
            );
            painter.line_segment(
                [c + egui::vec2(-6.0, 0.0), c + egui::vec2(-1.5, 4.5)],
                stroke,
            );
            back |= arrow.on_hover_text("back").clicked();
            ui.add_space(6.0);
            back |= click_text(ui, name, 13.0, palette.dim)
                .on_hover_text("back")
                .clicked();
        },
    );
    ui.add_space(8.0);
    hairline(ui, palette);
    ui.add_space(10.0);
    back
}

fn hairline(ui: &mut egui::Ui, palette: Theme) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 1.0), Sense::hover());
    ui.painter().hline(
        rect.x_range(),
        rect.center().y,
        Stroke::new(1.0_f32, mix_rgb(palette.row_alt, palette.dim, 0.35)),
    );
}

/// The content pane's heading (the chosen tab).
fn page_title(ui: &mut egui::Ui, text: &str, palette: Theme) {
    ui.add_space(2.0);
    glass_label(ui, text, 15.0, palette.fg);
}

/// One setting as a full-width tile: title and description on the left,
/// the control in a box of `control_w` on the right.
fn setting_card(
    ui: &mut egui::Ui,
    fill: Color32,
    palette: Theme,
    text: (&str, &str),
    control_w: f32,
    layout: egui::Layout,
    control: impl FnOnce(&mut egui::Ui),
) {
    settings_card(ui, fill, palette, |ui| {
        setting_row(ui, palette, text, control_w, layout, control);
    });
}

/// A tile's content without the frame (rows inside one card share it).
fn setting_row(
    ui: &mut egui::Ui,
    palette: Theme,
    text: (&str, &str),
    control_w: f32,
    layout: egui::Layout,
    control: impl FnOnce(&mut egui::Ui),
) {
    let (title, description) = text;
    let width = ui.available_width();
    let text_w = (width - control_w - 24.0).max(80.0);
    let painter = ui.painter();
    let title = painter.layout_no_wrap(
        title.to_string(),
        FontId::new(13.0, FontFamily::Monospace),
        palette.fg,
    );
    let description = painter.layout(
        description.to_string(),
        FontId::new(11.0, FontFamily::Monospace),
        palette.dim,
        text_w,
    );
    let gap = 3.0;
    let text_h = title.size().y + gap + description.size().y;
    let row_h = text_h.max(30.0);
    let (rect, _) = ui.allocate_exact_size(egui::vec2(width, row_h), Sense::hover());
    let top = rect.center().y - text_h / 2.0;
    let title_h = title.size().y;
    let painter = ui.painter();
    painter.galley(egui::pos2(rect.left(), top), title, palette.fg);
    painter.galley(
        egui::pos2(rect.left(), top + title_h + gap),
        description,
        palette.dim,
    );
    let control_rect =
        egui::Rect::from_min_max(egui::pos2(rect.right() - control_w, rect.top()), rect.max);
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(control_rect).layout(layout));
    control(&mut child);
}

/// A thin line between rows inside one card.
fn tile_divider(ui: &mut egui::Ui, palette: Theme) {
    let color =
        Color32::from_rgba_unmultiplied(palette.dim.r(), palette.dim.g(), palette.dim.b(), 50);
    let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 1.0), Sense::hover());
    ui.painter().line_segment(
        [rect.left_center(), rect.right_center()],
        Stroke::new(1.0_f32, color),
    );
}

/// A settings card: the same frame as a download row.
fn settings_card(
    ui: &mut egui::Ui,
    fill: Color32,
    palette: Theme,
    add_contents: impl FnOnce(&mut egui::Ui),
) {
    egui::Frame::NONE
        .fill(fill)
        .corner_radius(8)
        .stroke(Stroke::new(1.0_f32, palette.dim))
        .inner_margin(10.0)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 6.0;
            add_contents(ui);
        });
}

/// A sidebar row: lit and dotted when selected.
fn menu_row(ui: &mut egui::Ui, title: &str, selected: bool, palette: Theme) -> egui::Response {
    let width = ui.available_width();
    let (rect, response) = ui.allocate_exact_size(egui::vec2(width, 26.0), Sense::click());
    let painter = ui.painter();
    if response.hovered() {
        painter.rect_filled(rect, 3.0, palette.row_alt);
    }
    let color = if selected || response.hovered() {
        palette.fg
    } else {
        palette.dim
    };
    if selected {
        painter.circle_filled(
            egui::pos2(rect.left() + 9.0, rect.center().y),
            3.0,
            palette.fg,
        );
    }
    let title = painter.layout_no_wrap(
        title.to_string(),
        FontId::new(13.0, FontFamily::Monospace),
        color,
    );
    let pos = egui::pos2(
        rect.left() + MENU_INSET,
        rect.center().y - title.size().y / 2.0,
    );
    painter.galley(pos, title, color);
    click_cursor(response)
}

/// A small choice chip, outlined when selected.
fn route_chip(ui: &mut egui::Ui, text: &str, selected: bool, palette: Theme) -> egui::Response {
    let galley = ui.painter().layout_no_wrap(
        text.into(),
        FontId::new(12.0, FontFamily::Monospace),
        if selected { palette.fg } else { palette.dim },
    );
    let size = galley.size() + egui::vec2(14.0, 8.0);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    let color = if selected || response.hovered() {
        palette.fg
    } else {
        palette.dim
    };
    let painter = ui.painter();
    painter.galley(rect.min + egui::vec2(7.0, 4.0), galley, color);
    if selected {
        painter.rect_stroke(
            rect,
            4.0,
            Stroke::new(1.0_f32, color),
            egui::StrokeKind::Inside,
        );
    }
    click_cursor(response)
}

#[cfg(target_os = "macos")]
fn tint_slider(ui: &mut egui::Ui, value: &mut u8, palette: Theme, locked: bool) -> egui::Response {
    let min = config::GLASS_TINT_MIN;
    let max = config::GLASS_TINT_MAX;
    let knob_r = 5.0_f32;
    let width = ui.available_width().max(1.0);
    let sense = if locked {
        Sense::hover()
    } else {
        Sense::click_and_drag()
    };
    let (rect, mut response) = ui.allocate_exact_size(egui::vec2(width, 22.0), sense);
    let track = rect.shrink2(egui::vec2(knob_r, 0.0));
    let span = track.width().max(1.0);
    if !locked && (response.clicked() || response.dragged()) {
        if let Some(pointer) = response.interact_pointer_pos() {
            let t = ((pointer.x - track.left()) / span).clamp(0.0, 1.0);
            let next = min + (t * f32::from(max - min)).round() as u8;
            if next != *value {
                *value = next;
                response.mark_changed();
            }
        }
    }
    let t = f32::from(config::normalize_glass_tint(*value) - min) / f32::from(max - min);
    let y = track.center().y;
    let knob = egui::pos2(track.left() + t * span, y);
    let painter = ui.painter();
    painter.line_segment(
        [egui::pos2(track.left(), y), knob],
        Stroke::new(2.0_f32, palette.fg),
    );
    painter.line_segment(
        [knob, egui::pos2(track.right(), y)],
        Stroke::new(1.0_f32, palette.dim),
    );
    painter.circle_filled(knob, knob_r, if locked { palette.dim } else { palette.fg });
    if locked {
        response.on_hover_text("tint is locked at 100% in fullscreen")
    } else {
        click_cursor(response).on_hover_text("how heavy the theme wash sits on the blur")
    }
}

impl GuiApp {
    /// Browser buttons, "import cookies.txt…" and (in settings) "stop using".
    /// Returns the chosen source, or `Some(None)` for "stop using".
    pub(super) fn sign_in_choices(
        &mut self,
        ui: &mut egui::Ui,
        settings: bool,
    ) -> Option<Option<CookieSource>> {
        let palette = self.palette();
        let current = self.session.tools().and_then(|t| t.cookies);
        let mut chosen = None;
        let os_hint = |ui: &mut egui::Ui| {
            if let Some(hint) = cookies::os_hint() {
                ui.add(egui::Label::new(RichText::new(hint).size(12.0).color(palette.dim)).wrap());
            }
        };
        if let Some(testing) = &self.cookie_test {
            ui.label(RichText::new(testing).color(palette.dim));
            paint_progress(ui, palette.fg, palette.row_alt, None, None);
            // Kept while testing: that is when macOS shows the keychain prompt.
            os_hint(ui);
            return None;
        }
        ui.horizontal_wrapped(|ui| {
            if self.browsers.is_empty() {
                ui.label(RichText::new("no supported browser found").color(palette.dim));
            }
            for browser in &self.browsers {
                let selected = matches!(&current, Some(CookieSource::Browser { browser: b }) if b == browser.key);
                if ui
                    .selectable_label(selected, browser.label)
                    .on_hover_text(format!("use {}'s YouTube sign-in", browser.label))
                    .clicked()
                {
                    chosen = Some(Some(CookieSource::Browser {
                        browser: browser.key.to_string(),
                    }));
                }
            }
            let file_selected = matches!(current, Some(CookieSource::File { .. }));
            if ui
                .selectable_label(file_selected, "import cookies.txt…")
                .on_hover_text(cookies::COOKIES_TXT_HINT)
                .clicked()
            {
                if let Some(path) = rfd::FileDialog::new()
                    .set_title("choose a cookies.txt export")
                    .add_filter("cookies.txt", &["txt"])
                    .pick_file()
                {
                    chosen = Some(Some(CookieSource::File { path }));
                }
            }
            if settings && current.is_some() && ui.button("stop using").clicked() {
                chosen = Some(None);
            }
        });
        os_hint(ui);
        if let Some(error) = &self.cookie_error {
            ui.add(egui::Label::new(RichText::new(error).color(palette.fail)).wrap());
        }
        chosen
    }

    /// Settings as a page (torrenter): "← settings", a sidebar of tabs and
    /// one card per setting.
    pub(super) fn settings_page(&mut self, ui: &mut egui::Ui) {
        let palette = self.palette();
        if page_bar(ui, palette, "settings") {
            self.show_settings = false;
            return;
        }
        let height = ui.available_height();
        ui.horizontal_top(|ui| {
            ui.allocate_ui_with_layout(
                egui::vec2(SIDEBAR_W, height),
                egui::Layout::top_down(egui::Align::Min),
                |ui| {
                    ui.set_width(SIDEBAR_W);
                    ui.spacing_mut().item_spacing.y = 2.0;
                    ui.add_space(4.0);
                    for tab in SettingsTab::ALL {
                        if menu_row(ui, tab.label(), self.settings_tab == tab, palette).clicked() {
                            self.settings_tab = tab;
                        }
                    }
                },
            );
            let (line, _) = ui.allocate_exact_size(egui::vec2(1.0, height), Sense::hover());
            let edge = Color32::from_rgba_unmultiplied(
                palette.dim.r(),
                palette.dim.g(),
                palette.dim.b(),
                90,
            );
            ui.painter().line_segment(
                [line.center_top(), line.center_bottom()],
                Stroke::new(1.0_f32, edge),
            );
            ui.add_space(12.0);
            ui.vertical(|ui| {
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = CARD_GAP;
                        match self.settings_tab {
                            SettingsTab::Appearance => self.appearance_tab(ui, palette),
                            SettingsTab::Downloads => self.downloads_tab(ui, palette),
                            SettingsTab::SignIn => self.sign_in_tab(ui, palette),
                            SettingsTab::Updates => self.updates_tab(ui, palette),
                        }
                    });
            });
        });
    }

    fn appearance_tab(&mut self, ui: &mut egui::Ui, palette: Theme) {
        let fill = card_fill(palette.row);
        page_title(ui, "appearance", palette);
        let mut picked = None;
        // Swatches centred in the same box as the tint slider below.
        setting_card(
            ui,
            fill,
            palette,
            ("theme", "colour theme for every screen"),
            APPEARANCE_CONTROL_W,
            egui::Layout::left_to_right(egui::Align::Center),
            |ui| {
                let (swatch, gap) = (16.0, 10.0);
                ui.spacing_mut().item_spacing.x = gap;
                ui.add_space((APPEARANCE_CONTROL_W - (5.0 * swatch + 4.0 * gap)) / 2.0);
                ui.style_mut().interaction.interact_radius = 0.0;
                for id in ThemeId::ALL {
                    if theme_swatch(ui, theme(id).fg, self.theme == id, id.as_str()).clicked()
                        && self.theme != id
                    {
                        picked = Some(id);
                    }
                }
            },
        );
        if let Some(id) = picked {
            self.theme = id;
            let name = id.as_str().to_string();
            self.save_config(move |cfg| cfg.theme = Some(name));
        }
        #[cfg(target_os = "macos")]
        {
            let locked = self.viewport_fullscreen;
            let shown = config::effective_glass_tint(self.glass_tint, locked);
            let description = if locked {
                "locked at 100% in fullscreen"
            } else {
                "how strongly the theme colour sits on the window blur"
            };
            let mut persist = false;
            setting_card(
                ui,
                fill,
                palette,
                ("window tint", description),
                APPEARANCE_CONTROL_W,
                egui::Layout::right_to_left(egui::Align::Center),
                |ui| {
                    ui.spacing_mut().item_spacing.x = 10.0;
                    glass_label(
                        ui,
                        format!("{}%", config::glass_tint_percent(shown)),
                        12.0,
                        palette.fg,
                    );
                    ui.allocate_ui(egui::vec2(ui.available_width(), 22.0), |ui| {
                        if locked {
                            let mut locked_tint = shown;
                            tint_slider(ui, &mut locked_tint, palette, true);
                        } else {
                            let response = tint_slider(ui, &mut self.glass_tint, palette, false);
                            // Save once the drag ends, not on every frame of it.
                            if response.drag_stopped()
                                || (response.changed() && !response.dragged())
                            {
                                persist = true;
                            }
                        }
                    });
                },
            );
            if persist {
                let tint = self.glass_tint;
                self.save_config(move |cfg| cfg.glass_tint = config::normalize_glass_tint(tint));
            }
        }
    }

    fn downloads_tab(&mut self, ui: &mut egui::Ui, palette: Theme) {
        page_title(ui, "downloads", palette);
        let mut picked = None;
        setting_card(
            ui,
            card_fill(palette.row),
            palette,
            (
                "downloads at once",
                "how many downloads run together; the rest wait in list order. Paused downloads do not count",
            ),
            240.0,
            egui::Layout::right_to_left(egui::Align::Center),
            |ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                // right-to-left: listed in reverse so they read 1 → max
                for max in (1..=MAX_DOWNLOADS_CAP).rev() {
                    let on = self.max_downloads == max;
                    if route_chip(ui, &max.to_string(), on, palette).clicked() && !on {
                        picked = Some(max);
                    }
                }
            },
        );
        if let Some(max) = picked {
            self.max_downloads = max;
            self.session.set_max_downloads(max);
            self.save_config(move |cfg| cfg.max_downloads = Some(max));
        }
        let mut toggle = false;
        setting_card(
            ui,
            card_fill(palette.row),
            palette,
            (
                "add cover, tags and chapters",
                "the cover goes on mp4 and mp3 only; trimmed clips skip chapters. Applies to new downloads",
            ),
            SWITCH_CONTROL_W,
            egui::Layout::right_to_left(egui::Align::Center),
            |ui| {
                toggle = labeled_switch(ui, "", self.embed, palette).clicked();
            },
        );
        if toggle {
            self.embed = !self.embed;
            let embed = self.embed;
            self.save_config(move |cfg| cfg.embed = Some(embed));
        }
    }

    fn sign_in_tab(&mut self, ui: &mut egui::Ui, palette: Theme) {
        page_title(ui, "YouTube sign-in", palette);
        let current = self
            .session
            .tools()
            .and_then(|t| t.cookies)
            .map(|c| c.label())
            .unwrap_or_else(|| "not used".into());
        let mut choice = None;
        settings_card(ui, card_fill(palette.row), palette, |ui| {
            setting_row(
                ui,
                palette,
                (
                    "in use",
                    "only needed when YouTube asks to confirm you're not a bot. ytd reads the browser's YouTube cookies from disk and sends them only to YouTube",
                ),
                200.0,
                egui::Layout::right_to_left(egui::Align::Center),
                |ui| {
                    ui.label(RichText::new(&current).size(13.0).color(palette.fg));
                },
            );
            tile_divider(ui, palette);
            choice = self.sign_in_choices(ui, true);
        });
        match choice {
            // With the sign-in card showing, test on its video so that a
            // success shows it without another cookie read.
            Some(Some(source)) => match &self.fetch {
                Fetch::SignIn { url } => self.start_cookie_test(source, url.clone(), true),
                _ => self.start_cookie_test(source, ytdlp::COOKIE_TEST_URL.to_string(), false),
            },
            Some(None) => {
                self.apply_cookies(None);
                self.toast("YouTube sign-in no longer used");
            }
            None => {}
        }
    }

    fn updates_tab(&mut self, ui: &mut egui::Ui, palette: Theme) {
        let fill = card_fill(palette.row);
        page_title(ui, "updates", palette);
        let mut toggle = false;
        setting_card(
            ui,
            fill,
            palette,
            (
                "auto-update",
                "update ytd and its tools (yt-dlp, ffmpeg, deno) from GitHub Releases (same switch as the header)",
            ),
            SWITCH_CONTROL_W,
            egui::Layout::right_to_left(egui::Align::Center),
            |ui| {
                toggle = labeled_switch(ui, "", self.auto_update, palette).clicked();
            },
        );
        if toggle {
            self.set_auto_update(!self.auto_update);
        }
        if self.tool_rows.is_none() {
            let cfg = config::load_config();
            self.tool_rows = Some(
                Tool::ALL
                    .into_iter()
                    .map(|tool| ToolRow {
                        key: tool.key(),
                        version: cfg
                            .tools
                            .get(tool.key())
                            .map(|r| r.version.clone())
                            .unwrap_or_else(|| "system".into()),
                        location: tools::locate(tool)
                            .map(|p| p.display().to_string())
                            .unwrap_or_else(|| "missing".into()),
                    })
                    .collect(),
            );
        }
        let busy = self.session.any_running() || self.tools_installing();
        let checking = self.tools_checking;
        let mut update_tools = false;
        settings_card(ui, fill, palette, |ui| {
            for (index, row) in self.tool_rows.iter().flatten().enumerate() {
                if index > 0 {
                    tile_divider(ui, palette);
                }
                setting_row(
                    ui,
                    palette,
                    (row.key, &row.location),
                    200.0,
                    egui::Layout::right_to_left(egui::Align::Center),
                    |ui| {
                        ui.label(RichText::new(&row.version).size(12.0).color(palette.fg));
                    },
                );
            }
            tile_divider(ui, palette);
            ui.horizontal(|ui| {
                let label = if checking {
                    "checking…"
                } else {
                    "update tools"
                };
                let response = ui.add_enabled(!busy && !checking, egui::Button::new(label));
                if response.clicked() {
                    update_tools = true;
                }
                if busy {
                    response.on_disabled_hover_text("wait for downloads to finish");
                }
                if ui.button("open tools folder").clicked() {
                    let dir = config::tools_dir();
                    let _ = std::fs::create_dir_all(&dir);
                    let _ = open::that(&dir);
                }
            });
        });
        if update_tools {
            // Only what is missing or behind its latest release gets
            // downloaded; GitHub is asked now, off the GUI thread.
            if self.tx.send(WorkerCmd::CheckTools).is_ok() {
                self.tools_checking = true;
                self.push_toast(CHECKING_TOOLS.into(), false, None, None);
            } else {
                self.toast_fail("could not check for tool updates: the worker stopped");
            }
        }
    }
}
