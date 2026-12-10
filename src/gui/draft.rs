use super::*;

const THUMB: Vec2 = Vec2::new(208.0, 117.0);
/// Header rows, as in torrenter: the URL box and the download-folder row.
const URL_H: f32 = 28.0;
const DEST_H: f32 = 22.0;
/// Room the × glyph takes at the right end of the URL box (beyond the usual
/// 8 px text margin), so typed text stops short of it.
const CLEAR_GLYPH_ROOM: f32 = 16.0;
/// How long to wait for the clipboard's text after asking for it: an empty
/// or unreadable clipboard sends nothing back.
const PASTE_WAIT: Duration = Duration::from_millis(300);
pub(super) struct Draft {
    pub(super) url: String,
    /// The fetch this draft came from: its thumbnail arrives with this seq.
    pub(super) seq: u64,
    info: VideoInfo,
    pub(super) thumb: Option<egui::TextureHandle>,
    pub(super) thumb_state: ThumbState,
    pub(super) kind: DownloadKind,
    pub(super) video: Option<String>,
    audio: Option<String>,
    pub(super) name: String,
    pub(super) trim_start: String,
    pub(super) trim_end: String,
}

#[derive(PartialEq)]
pub(super) enum ThumbState {
    Loading,
    Loaded,
    Missing,
}

impl Draft {
    pub(super) fn new(url: String, seq: u64, info: VideoInfo) -> Self {
        let name = default_name(&info.title);
        let mut draft = Self {
            url,
            seq,
            thumb: None,
            thumb_state: if info.thumbnail_url().is_some() {
                ThumbState::Loading
            } else {
                ThumbState::Missing
            },
            info,
            kind: DownloadKind::Merged,
            video: None,
            audio: None,
            name,
            trim_start: String::new(),
            trim_end: String::new(),
        };
        draft.reset_formats();
        draft
    }

    fn reset_formats(&mut self) {
        self.video = self
            .info
            .video_choices(self.kind)
            .first()
            .map(|f| f.format_id.clone());
        self.audio = self
            .info
            .audio_choices(self.kind)
            .first()
            .map(|f| f.format_id.clone());
    }

    fn ext(&self) -> Option<String> {
        match self.kind {
            DownloadKind::Merged => Some("mp4".into()),
            DownloadKind::Audio => Some("mp3".into()),
            _ => self
                .video
                .as_deref()
                .and_then(|id| self.info.format(id))
                .map(|f| f.ext.clone()),
        }
    }

    /// The request, or why it cannot be queued yet.
    pub(super) fn request(&self, dir: &Path, embed: bool) -> Result<DownloadRequest, String> {
        let trim = TrimRange::parse(&self.trim_start, &self.trim_end).map_err(|e| e.to_string())?;
        let video = if self.kind == DownloadKind::Audio {
            None
        } else {
            Some(
                self.video
                    .clone()
                    .ok_or("no video format for this choice")?,
            )
        };
        let audio = if self.kind.needs_audio() {
            Some(
                self.audio
                    .clone()
                    .ok_or("no audio format for this choice")?,
            )
        } else {
            None
        };
        let expected_size = [video.as_deref(), audio.as_deref()]
            .into_iter()
            .flatten()
            .filter_map(|id| self.info.format(id).and_then(|f| f.size()))
            .sum();
        Ok(DownloadRequest {
            url: self.url.clone(),
            title: self.info.title.clone(),
            kind: self.kind,
            video_format: video,
            audio_format: audio,
            name: clean_name(&self.name, self.ext().as_deref()),
            dir: dir.to_path_buf(),
            trim_start: trim.start,
            trim_end: trim.end,
            expected_size,
            embed,
        })
    }
}

enum DraftAction {
    Queue(DownloadRequest),
    Dismiss,
    /// The tile's link was clicked: copy it.
    CopyLink(String),
}

pub(super) fn card<R>(
    ui: &mut egui::Ui,
    palette: Theme,
    add: impl FnOnce(&mut egui::Ui) -> R,
) -> R {
    egui::Frame::NONE
        .fill(card_fill(palette.row))
        .stroke(Stroke::new(1.0_f32, palette.dim))
        .corner_radius(8)
        .inner_margin(12)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui)
        })
        .inner
}

fn draft_ui(
    ui: &mut egui::Ui,
    draft: &mut Draft,
    palette: Theme,
    dir: &Path,
    embed: bool,
) -> Option<DraftAction> {
    let mut action = None;
    card(ui, palette, |ui| {
        ui.horizontal_top(|ui| {
            match &draft.thumb {
                Some(texture) => {
                    ui.add(
                        egui::Image::from_texture(egui::load::SizedTexture::new(
                            texture.id(),
                            THUMB,
                        ))
                        .corner_radius(6),
                    );
                }
                None => {
                    let (rect, _) = ui.allocate_exact_size(THUMB, Sense::hover());
                    ui.painter().rect_filled(rect, 6.0, palette.row_alt);
                    let text = if draft.thumb_state == ThumbState::Loading {
                        "loading…"
                    } else {
                        "no preview"
                    };
                    ui.painter().text(
                        rect.center(),
                        egui::Align2::CENTER_CENTER,
                        text,
                        egui::FontId::monospace(12.0),
                        palette.dim,
                    );
                }
            }
            ui.vertical(|ui| {
                ui.add(
                    egui::Label::new(RichText::new(&draft.info.title).size(15.0).strong()).wrap(),
                );
                let mut meta = Vec::new();
                if let Some(uploader) = &draft.info.uploader {
                    meta.push(uploader.clone());
                }
                let duration = draft.info.duration_text();
                if !duration.is_empty() {
                    meta.push(duration);
                }
                if !meta.is_empty() {
                    ui.label(RichText::new(meta.join(" · ")).color(palette.dim));
                }
                // The link this tile is for: the box above empties once it
                // shows. Long links keep both ends, cut to the width there
                // is; a click copies the whole link.
                let font = FontId::monospace(12.0);
                let char_w = ui.fonts(|fonts| fonts.glyph_width(&font, 'x')).max(1.0);
                // One character of slack so rounding never wraps an exact fit.
                let fits = ((ui.available_width() / char_w).floor() - 1.0).max(8.0) as usize;
                let link = egui::Label::new(
                    RichText::new(truncate_middle(&draft.url, fits))
                        .font(font)
                        .color(palette.dim),
                )
                .sense(Sense::click());
                if click_cursor(ui.add(link))
                    .on_hover_text(format!("{}\nclick to copy", draft.url))
                    .clicked()
                {
                    action = Some(DraftAction::CopyLink(draft.url.clone()));
                }
                ui.horizontal_wrapped(|ui| {
                    for kind in DownloadKind::ALL {
                        let response = ui
                            .selectable_label(draft.kind == kind, kind.short())
                            .on_hover_text(kind.label());
                        if response.clicked() && draft.kind != kind {
                            draft.kind = kind;
                            draft.reset_formats();
                        }
                    }
                });
            });
        });
        ui.add_space(4.0);

        egui::Grid::new("draft-grid")
            .num_columns(2)
            .spacing([12.0, 8.0])
            .show(ui, |ui| {
                if draft.kind != DownloadKind::Audio {
                    let label = if draft.kind == DownloadKind::Single {
                        "format"
                    } else {
                        "video"
                    };
                    ui.label(RichText::new(label).color(palette.dim));
                    format_combo(
                        ui,
                        palette,
                        "video-combo",
                        &draft.info.video_choices(draft.kind),
                        &mut draft.video,
                    );
                    ui.end_row();
                }
                if draft.kind.needs_audio() {
                    ui.label(RichText::new("audio").color(palette.dim));
                    format_combo(
                        ui,
                        palette,
                        "audio-combo",
                        &draft.info.audio_choices(draft.kind),
                        &mut draft.audio,
                    );
                    ui.end_row();
                }
                ui.label(RichText::new("name").color(palette.dim));
                ui.horizontal(|ui| {
                    let ext = draft.ext().map(|e| format!(".{e}")).unwrap_or_default();
                    ui.add(
                        egui::TextEdit::singleline(&mut draft.name)
                            .desired_width((ui.available_width() - 70.0).max(160.0)),
                    );
                    ui.label(RichText::new(ext).color(palette.dim));
                });
                ui.end_row();
                ui.label(RichText::new("trim").color(palette.dim));
                ui.horizontal(|ui| {
                    ui.add(
                        egui::TextEdit::singleline(&mut draft.trim_start)
                            .hint_text(RichText::new("start").color(palette.dim))
                            .desired_width(90.0),
                    );
                    ui.label(RichText::new("to").color(palette.dim));
                    ui.add(
                        egui::TextEdit::singleline(&mut draft.trim_end)
                            .hint_text(RichText::new("end").color(palette.dim))
                            .desired_width(90.0),
                    );
                    ui.label(
                        RichText::new("3 · 3:00 · 1:02:03")
                            .size(11.0)
                            .color(palette.dim),
                    );
                });
                ui.end_row();
            });

        let request = draft.request(dir, embed);
        if let Err(error) = &request {
            ui.label(RichText::new(error).color(palette.fail));
        }
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            let ready = request.is_ok();
            if tile_button(ui, palette, "add to queue", true, ready).clicked() {
                if let Ok(request) = request.clone() {
                    action = Some(DraftAction::Queue(request));
                }
            }
            if tile_button(ui, palette, "dismiss", false, true).clicked() {
                action = Some(DraftAction::Dismiss);
            }
        });
    });
    action
}

/// A button inside a card. egui's buttons take the card's own fill and no
/// border, so they read as text there: this one has a darker fill and a
/// border, lit (fg, lighter fill) on hover or press. `primary` keeps the
/// border and text in fg (torrenter's "save account"). Disabled, it stays
/// dim and ignores clicks.
fn tile_button(
    ui: &mut egui::Ui,
    palette: Theme,
    text: &str,
    primary: bool,
    enabled: bool,
) -> egui::Response {
    let galley = ui.painter().layout_no_wrap(
        text.to_string(),
        FontId::monospace(13.0),
        Color32::PLACEHOLDER,
    );
    let size = egui::vec2(galley.size().x + 24.0, 26.0);
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (rect, response) = ui.allocate_exact_size(size, sense);
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled, text));
    // Keyboard focus lights it like hover does.
    let lit = enabled
        && (response.hovered() || response.is_pointer_button_down_on() || response.has_focus());
    let ink = if enabled && (primary || lit) {
        palette.fg
    } else {
        palette.dim
    };
    let fill = if lit { palette.row_alt } else { palette.bg };
    let painter = ui.painter();
    painter.rect(
        rect,
        4.0,
        fill,
        Stroke::new(1.0_f32, ink),
        egui::StrokeKind::Inside,
    );
    painter.galley(rect.center() - galley.size() / 2.0, galley, ink);
    if enabled {
        click_cursor(response)
    } else {
        response
    }
}

fn format_combo(
    ui: &mut egui::Ui,
    palette: Theme,
    id: &str,
    choices: &[&ytdlp::Format],
    selected: &mut Option<String>,
) {
    if choices.is_empty() {
        ui.label("none available for this choice");
        return;
    }
    let current = selected
        .as_deref()
        .and_then(|id| choices.iter().find(|f| f.format_id == id))
        .map(|f| f.label())
        .unwrap_or_else(|| "choose…".into());
    // The list opens over the window glass: give it a solid fill so the
    // rows behind it do not show through (torrenter's solid_popup_below).
    ui.scope(|ui| {
        let solid = Color32::from_rgb(palette.row.r(), palette.row.g(), palette.row.b());
        ui.visuals_mut().window_fill = solid;
        ui.visuals_mut().panel_fill = solid;
        egui::ComboBox::from_id_salt(id)
            .selected_text(current)
            .width(ui.available_width().min(420.0))
            .show_ui(ui, |ui| {
                for format in choices {
                    let chosen = selected.as_deref() == Some(format.format_id.as_str());
                    if ui.selectable_label(chosen, format.label()).clicked() {
                        *selected = Some(format.format_id.clone());
                    }
                }
            });
    });
}

/// The first http(s) link in pasted text, without punctuation around it.
/// A closing bracket stays when the link opens one itself
/// (`…/Big_Buck_Bunny_(film)`).
fn first_link(text: &str) -> Option<String> {
    text.split_whitespace().find_map(|token| {
        let token = trim_link_end(token.trim_start_matches(['<', '(', '[', '"', '\'']));
        let (scheme, rest) = token.split_once("://")?;
        let scheme = scheme.to_ascii_lowercase();
        let link = format!("{scheme}://{rest}");
        (matches!(scheme.as_str(), "http" | "https")
            && reqwest::Url::parse(&link).is_ok_and(|url| url.host_str().is_some()))
        .then_some(link)
    })
}

/// Drops trailing punctuation, and closing brackets the link did not open.
/// Each bracket is counted once, so a long run of closers stays linear.
fn trim_link_end(token: &str) -> &str {
    let pairs = [('(', ')'), ('[', ']'), ('<', '>')];
    let open = pairs.map(|(o, _)| token.matches(o).count());
    let mut close = pairs.map(|(_, c)| token.matches(c).count());
    let mut end = token.len();
    while let Some(last) = token[..end].chars().next_back() {
        if matches!(last, '"' | '\'' | '.' | ',' | ';' | '!' | '?') {
            end -= 1;
            continue;
        }
        match pairs.iter().position(|&(_, c)| c == last) {
            Some(i) if open[i] < close[i] => {
                close[i] -= 1;
                end -= 1;
            }
            _ => break,
        }
    }
    &token[..end]
}

/// A clipboard in the empty link box's right end: pastes and fetches.
fn paste_glyph(ui: &mut egui::Ui, palette: Theme, field: egui::Rect) -> egui::Response {
    let size = egui::vec2(9.0, 11.0);
    let center = egui::pos2(field.right() - 8.0 - size.x / 2.0, field.center().y);
    let hit = egui::Rect::from_center_size(center, egui::vec2(18.0, 18.0));
    // click_and_drag for the same reason as the clear glyph.
    let response = ui.interact(
        hit,
        ui.id().with("url-paste-glyph"),
        Sense::click_and_drag(),
    );
    let color = if response.hovered() || response.has_focus() {
        palette.fg
    } else {
        palette.dim
    };
    let board = egui::Rect::from_center_size(center + egui::vec2(0.0, 0.5), size);
    let painter = ui.painter();
    painter.rect_stroke(
        board,
        1.5,
        Stroke::new(1.2_f32, color),
        egui::StrokeKind::Inside,
    );
    let clip = egui::Rect::from_center_size(
        egui::pos2(board.center().x, board.top()),
        egui::vec2(4.5, 2.6),
    );
    painter.rect_filled(clip, 0.8, color);
    for y in [board.top() + 4.5, board.top() + 7.0] {
        painter.line_segment(
            [
                egui::pos2(board.left() + 2.5, y),
                egui::pos2(board.right() - 2.5, y),
            ],
            Stroke::new(1.0_f32, color),
        );
    }
    response
        .widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, "paste link"));
    click_cursor(response).on_hover_text("paste link")
}

/// Inside the URL box, at its right end: clear it. `field` is the whole
/// box, border included; the × sits 8 px inside its right edge.
fn clear_glyph(ui: &mut egui::Ui, palette: Theme, field: egui::Rect) -> egui::Response {
    const ARM: f32 = 4.0;
    let center = egui::pos2(field.right() - 8.0 - ARM, field.center().y);
    let hit = egui::Rect::from_center_size(center, egui::vec2(18.0, 18.0));
    // click_and_drag, like the TextEdit under it: otherwise egui gives the
    // press's drag to the TextEdit, which takes focus and moves the caret.
    let response = ui.interact(
        hit,
        ui.id().with("url-clear-glyph"),
        Sense::click_and_drag(),
    );
    let color = if response.hovered() || response.has_focus() {
        palette.fg
    } else {
        palette.dim
    };
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, "clear"));
    let stroke = Stroke::new(1.4_f32, color);
    let painter = ui.painter();
    painter.line_segment(
        [
            center + egui::vec2(-ARM, -ARM),
            center + egui::vec2(ARM, ARM),
        ],
        stroke,
    );
    painter.line_segment(
        [
            center + egui::vec2(-ARM, ARM),
            center + egui::vec2(ARM, -ARM),
        ],
        stroke,
    );
    click_cursor(response).on_hover_text("clear (Esc)")
}

fn dest_glyph(ui: &mut egui::Ui, palette: Theme) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(egui::vec2(16.0, 16.0), Sense::click());
    paint_folder(ui.painter(), rect, palette.fg);
    click_cursor(response).on_hover_text("choose download folder")
}

fn paint_folder(painter: &egui::Painter, rect: egui::Rect, color: Color32) {
    let stroke = Stroke::new(1.2_f32, color);
    let tab = egui::Rect::from_min_max(
        egui::pos2(rect.left() + 1.5, rect.top() + 3.0),
        egui::pos2(rect.left() + 7.0, rect.top() + 6.5),
    );
    let body = egui::Rect::from_min_max(
        egui::pos2(rect.left() + 1.5, rect.top() + 6.0),
        egui::pos2(rect.right() - 1.5, rect.bottom() - 2.0),
    );
    painter.rect_stroke(tab, 1.0, stroke, egui::StrokeKind::Inside);
    painter.rect_stroke(body, 1.2, stroke, egui::StrokeKind::Inside);
}

fn pick_folder(start: &Path) -> Option<PathBuf> {
    let mut dialog = rfd::FileDialog::new().set_title("download folder");
    if start.exists() {
        dialog = dialog.set_directory(start);
    } else if let Some(parent) = start.parent().filter(|path| path.exists()) {
        dialog = dialog.set_directory(parent);
    }
    dialog.pick_folder()
}

impl GuiApp {
    /// Fetch `url`'s info. A preview already showing stays until the new
    /// one replaces it.
    pub(super) fn start_fetch(&mut self, url: String) {
        self.paste_pending = None;
        let url = url.trim().to_string();
        if url.is_empty() {
            return;
        }
        if !(url.starts_with("http://") || url.starts_with("https://")) {
            self.fetch = Fetch::Failed("paste a full link starting with https://".into());
            return;
        }
        let Some(tools) = self.session.tools() else {
            self.toast_fail("tools are not ready yet");
            return;
        };
        self.fetch_seq += 1;
        self.fetch = Fetch::Loading;
        // A sign-in test still running no longer retries an older link.
        self.cookie_retry = None;
        let _ = self.tx.send(WorkerCmd::Fetch {
            seq: self.fetch_seq,
            url,
            tools,
        });
    }

    /// Show `info` as the draft for `url`, and fetch its thumbnail. The link
    /// moves into the tile: the box empties for the next one, unless another
    /// link was typed meanwhile.
    pub(super) fn show_info(&mut self, seq: u64, url: String, info: VideoInfo) {
        if self.url.trim() == url {
            self.url.clear();
        }
        let thumb = info.thumbnail_url();
        self.fetch = Fetch::Idle;
        self.draft = Some(Box::new(Draft::new(url, seq, info)));
        if let Some(thumb) = thumb {
            let _ = self.tx.send(WorkerCmd::Thumb { seq, url: thumb });
        }
    }

    /// The URL box: bordered (dim, lit on hover or focus), with a × that
    /// clears it at its right end. Enter fetches; × or Esc clear the box and
    /// cancel a fetch, but keep a preview tile.
    pub(super) fn url_row(&mut self, ui: &mut egui::Ui) {
        let ready = matches!(self.tools_state, ToolsState::Ready);
        let palette = self.palette();
        let mut clear = false;
        let mut fetch = false;
        let mut paste = false;
        ui.allocate_ui_with_layout(
            egui::vec2(ui.available_width(), URL_H),
            egui::Layout::left_to_right(egui::Align::Center),
            |ui| {
                let gap = 8.0;
                ui.spacing_mut().item_spacing.x = gap;
                let button_w = 90.0;
                let field_w = (ui.available_width() - gap - button_w).max(200.0);
                let edit_w = (field_w - 16.0 - CLEAR_GLYPH_ROOM).max(160.0);
                let input_id = ui.make_persistent_id("download-url");
                let focused = ui.memory(|memory| memory.has_focus(input_id));
                let mut edit = TextEdit::singleline(&mut self.url)
                    .id(input_id)
                    .font(FontId::new(14.0, FontFamily::Monospace))
                    .desired_width(edit_w)
                    .margin(egui::Margin {
                        left: 8,
                        right: 8 + CLEAR_GLYPH_ROOM as i8,
                        top: 5,
                        bottom: 5,
                    });
                if !focused {
                    edit = edit.hint_text(
                        RichText::new("paste a video link and press Enter").color(palette.dim),
                    );
                }
                let boxed = ui.allocate_ui_with_layout(
                    egui::vec2(field_w, URL_H),
                    egui::Layout::left_to_right(egui::Align::Center),
                    |ui| {
                        bordered_field(ui, palette);
                        ui.add(edit)
                    },
                );
                let field = boxed.inner;
                // The box's rect, as torrenter's file glyph uses: the
                // TextEdit's own response rect leaves out its margins, so
                // a glyph placed from it sits 24 px short of the border.
                if self.url.is_empty() {
                    paste = paste_glyph(ui, palette, boxed.response.rect).clicked();
                } else if clear_glyph(ui, palette, boxed.response.rect).clicked() {
                    clear = true;
                }
                // egui drops focus on Esc, so look at both.
                if (field.has_focus() || field.lost_focus())
                    && ui.input(|input| input.key_pressed(egui::Key::Escape))
                {
                    clear = true;
                }
                let entered =
                    field.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter));
                let clicked = ui
                    .add_enabled(
                        ready && !self.url.trim().is_empty(),
                        egui::Button::new("fetch").min_size(egui::vec2(button_w, URL_H)),
                    )
                    .clicked();
                fetch = ready && (entered || clicked);
            },
        );
        if clear {
            self.clear_input();
        } else if fetch {
            self.start_fetch(self.url.clone());
        }
        if paste {
            ui.ctx()
                .send_viewport_cmd(egui::ViewportCommand::RequestPaste);
            ui.ctx().request_repaint();
            self.paste_pending = Some(Instant::now());
        } else if self.paste_pending.is_some() {
            self.take_paste(ui.ctx());
        }
    }

    /// The paste glyph's answer: the first link in the clipboard fills the
    /// box and is fetched once the tools are ready. Overwrites rather than
    /// appends, because a focused link box also inserts the same Paste event.
    /// Text without a link is left as it is: it may be the user's own paste.
    fn take_paste(&mut self, ctx: &egui::Context) {
        let Some(asked) = self.paste_pending else {
            return;
        };
        if asked.elapsed() > PASTE_WAIT {
            self.paste_pending = None;
            self.toast("no link in the clipboard");
            return;
        }
        let pasted = ctx.input(|input| {
            input.events.iter().find_map(|event| match event {
                egui::Event::Paste(text) => Some(text.clone()),
                _ => None,
            })
        });
        let Some(text) = pasted else {
            ctx.request_repaint();
            return;
        };
        self.paste_pending = None;
        let Some(link) = first_link(&text) else {
            self.toast("no link in the clipboard");
            return;
        };
        self.url = link.clone();
        if matches!(self.tools_state, ToolsState::Ready) {
            self.start_fetch(link);
        }
    }

    /// Start over: empty the box and drop the loading, error or sign-in card
    /// below it. A fetch still running is abandoned (its result no longer
    /// matches `fetch_seq`), and a sign-in test no longer refetches when it
    /// ends. A preview tile holds its own link and has **dismiss**, so it
    /// stays.
    fn clear_input(&mut self) {
        self.url.clear();
        self.paste_pending = None;
        self.fetch_seq += 1;
        self.fetch = Fetch::Idle;
        self.cookie_retry = None;
    }

    /// The download folder under the URL box: click the glyph or the path to
    /// choose another. New downloads go there; queued ones keep theirs.
    pub(super) fn folder_row(&mut self, ui: &mut egui::Ui) {
        let palette = self.palette();
        let (row, _) =
            ui.allocate_exact_size(egui::vec2(ui.available_width(), DEST_H), Sense::hover());
        let mut pick = false;
        ui.allocate_new_ui(
            egui::UiBuilder::new()
                .max_rect(row)
                .layout(egui::Layout::left_to_right(egui::Align::Center)),
            |ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                let glyph = dest_glyph(ui, palette);
                let full = self.download_dir.display().to_string();
                let path = click_text(ui, truncate_middle(&full, 72), 12.0, palette.dim)
                    .on_hover_text(full);
                pick = glyph.clicked() || path.clicked();
            },
        );
        if pick {
            if let Some(dir) = pick_folder(&self.download_dir) {
                self.set_download_dir(dir);
            }
        }
    }

    fn set_download_dir(&mut self, dir: PathBuf) {
        self.download_dir = dir.clone();
        self.save_config(move |cfg| cfg.download_dir = Some(dir));
    }

    pub(super) fn fetch_area(&mut self, ui: &mut egui::Ui) {
        let palette = self.palette();
        let mut action = None;
        // The sign-in card needs `&mut self`: render it from a snapshot.
        if let Fetch::SignIn { url } = &self.fetch {
            let url = url.clone();
            let chosen = card(ui, palette, |ui| {
                ui.label(
                    RichText::new("YouTube wants a signed-in browser")
                        .size(15.0)
                        .strong(),
                );
                ui.add(
                    egui::Label::new(
                        RichText::new(
                            "YouTube is asking this computer to confirm it is not a bot. ytd can use the YouTube sign-in from one of your browsers: it reads that browser's YouTube cookies from disk and sends them only to YouTube.",
                        )
                        .color(palette.dim),
                    )
                    .wrap(),
                );
                ui.label(RichText::new("use the sign-in from:").color(palette.dim));
                self.sign_in_choices(ui, false)
            });
            if let Some(Some(source)) = chosen {
                self.start_cookie_test(source, url, true);
            }
        }
        match &self.fetch {
            Fetch::Idle => {}
            Fetch::Loading => {
                card(ui, palette, |ui| {
                    ui.label(RichText::new("fetching video info…").color(palette.dim));
                    paint_progress(ui, palette.fg, palette.row_alt, None, None);
                });
            }
            Fetch::Failed(error) => {
                let error = error.clone();
                card(ui, palette, |ui| {
                    ui.label(RichText::new(error).color(palette.fail));
                });
            }
            // Drawn above, before this match borrows `self.fetch`.
            Fetch::SignIn { .. } => {}
        }
        // The box no longer holds the draft's link (it moved into the tile),
        // so queueing or dismissing leaves whatever is typed there alone.
        if let Some(draft) = self.draft.as_mut() {
            if !matches!(self.fetch, Fetch::Idle) {
                ui.add_space(8.0);
            }
            action = draft_ui(ui, draft, palette, &self.download_dir, self.embed);
        }
        match action {
            Some(DraftAction::Queue(request)) => match self.session.queue(request) {
                Ok(_) => {
                    self.draft = None;
                    // A leftover search must not hide the new job.
                    self.job_query.clear();
                    self.session.persist(true);
                }
                Err(error) => self.toast_fail(error),
            },
            Some(DraftAction::Dismiss) => self.draft = None,
            Some(DraftAction::CopyLink(url)) => {
                ui.ctx().copy_text(url);
                self.toast("link copied");
            }
            None => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn first_link_takes_the_first_web_link() {
        let link = "https://www.youtube.com/watch?v=aqz-KE-bpKQ";
        assert_eq!(first_link(link).as_deref(), Some(link));
        assert_eq!(
            first_link(&format!("  \n{link}\r\n")).as_deref(),
            Some(link)
        );
        assert_eq!(
            first_link(&format!("watch this: <{link}>, then http://example.com/b")).as_deref(),
            Some(link)
        );
        assert_eq!(
            first_link("HTTP://Example.com/x.").as_deref(),
            Some("http://Example.com/x"),
            "the scheme is lowercased so start_fetch accepts it"
        );
        let closers = format!("https://example.com/a{}", ")".repeat(200_000));
        assert_eq!(
            first_link(&closers).as_deref(),
            Some("https://example.com/a")
        );
        assert_eq!(
            first_link("(see https://en.wikipedia.org/wiki/Big_Buck_Bunny_(film)).").as_deref(),
            Some("https://en.wikipedia.org/wiki/Big_Buck_Bunny_(film)")
        );
        assert_eq!(
            first_link("[https://example.com/a]").as_deref(),
            Some("https://example.com/a")
        );
        assert_eq!(first_link("no link here"), None);
        assert_eq!(first_link("ftp://example.com/file"), None);
        assert_eq!(first_link("https://"), None);
        assert_eq!(first_link(""), None);
    }
}
