//! The egui desktop app: paste a link, preview it, pick what to download,
//! and watch the queue. Styled after torrenter: monospace text, dark
//! palettes, custom-painted progress bars with a sliding "busy" segment.
//!
//! The UI thread never blocks on the network: tool installs, video info and
//! thumbnails run on a worker thread with its own Tokio runtime, and
//! downloads run inside [`Session`].

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};

use eframe::egui::emath::GuiRounding as _;
use eframe::egui::{self, Color32, FontFamily, FontId, RichText, Sense, Stroke, TextEdit, Vec2};

use crate::config;
use crate::cookies::{self, Browser, CookieSource};
use crate::progress::{self, format_eta, format_size, format_speed, JobSnapshot, ProgressHandle};
use crate::request::{clean_name, default_name, DownloadKind, DownloadRequest};
use crate::session::{Hydrate, Job, Session, SessionEvent};
use crate::slots::{DEFAULT_MAX_DOWNLOADS, MAX_DOWNLOADS_CAP};
use crate::tools::{self, Tool, ToolPaths};
use crate::trim::TrimRange;
use crate::update::{self, AppKind, AvailableUpdate};
use crate::ytdlp::{self, VideoInfo};

mod draft;
mod queue;
mod settings;
mod theme;
mod widgets;
mod worker;

use draft::*;
use settings::*;
use theme::*;
use widgets::*;
use worker::*;

const WINDOW_INNER: [f32; 2] = [980.0, 680.0];
const WINDOW_MIN: [f32; 2] = [720.0, 480.0];
const INDETERMINATE_SPAN: f32 = 0.28;
const INDETERMINATE_HZ: f32 = 0.4;
const SLIDER_REPAINT: Duration = Duration::from_millis(16);
/// "restart now": how long to wait for paused downloads to stop, then for
/// settings writes to finish (the same limits as quitting).
const RESTART_JOBS_WAIT: Duration = Duration::from_secs(5);
const RESTART_SAVES_WAIT: Duration = Duration::from_secs(2);

/// A "restart now" in progress.
struct Restart {
    /// Jobs this restart paused, resumed if the relaunch fails.
    paused: Vec<u64>,
    jobs_until: Instant,
}

/// Start of the loader toast while a ytd update downloads.
const INSTALLING_UPDATE: &str = "installing ytd ";
/// Toast shown while "update tools" asks GitHub what is out of date.
const CHECKING_TOOLS: &str = "checking tools…";
const GUTTER: f32 = 12.0;
/// Frames to retry installing the macOS window glass before giving up.
const GLASS_ATTEMPTS: u32 = 120;
/// Points (before scaling) of a footer mark's side.
const FOOTER_MARK: f32 = 13.0;

fn viewport() -> egui::ViewportBuilder {
    let viewport = egui::ViewportBuilder::default()
        .with_app_id("ytd")
        .with_title(crate::banner())
        .with_inner_size(WINDOW_INNER)
        .with_min_inner_size(WINDOW_MIN)
        .with_icon(Arc::new(crate::icon::app_icon()));
    // The window glass shows through a transparent surface (macOS only).
    #[cfg(target_os = "macos")]
    let viewport = viewport.with_transparent(true);
    viewport
}

pub fn run() -> eframe::Result<()> {
    update::cleanup_replaced_binary();
    let options = eframe::NativeOptions {
        viewport: viewport(),
        // Linux compositors can miss frames with vsync on (as in torrenter).
        vsync: !cfg!(target_os = "linux"),
        ..Default::default()
    };
    eframe::run_native("ytd", options, Box::new(|cc| Ok(Box::new(GuiApp::new(cc)))))
}

enum ToolsState {
    Checking,
    Installing,
    Ready,
    Failed(String),
}

enum Fetch {
    Idle,
    Loading,
    Failed(String),
    /// YouTube answered "confirm you're not a bot" for `url`.
    SignIn {
        url: String,
    },
}

struct Toast {
    id: u64,
    text: String,
    fail: bool,
    expires_at: Option<Instant>,
    progress: Option<Arc<JobSnapshot>>,
}

pub struct GuiApp {
    theme: ThemeId,
    session: Session,
    tx: Sender<WorkerCmd>,
    events: Receiver<WorkerEvent>,
    tools_state: ToolsState,
    /// ytd's own ffmpeg is installing while a usable fallback (an ffmpeg on
    /// PATH) already runs the app: `tools_state` stays Ready meanwhile.
    tools_background: bool,
    url: String,
    fetch_seq: u64,
    fetch: Fetch,
    /// The preview tile. Kept apart from `fetch` so that fetching the next
    /// link (or a link that fails) leaves it on screen until a new preview
    /// replaces it, or it is queued or dismissed.
    draft: Option<Box<Draft>>,
    toasts: Vec<Toast>,
    toast_seq: u64,
    show_settings: bool,
    download_dir: PathBuf,
    /// Add the cover, tags and chapters to new jobs (`config.embed`).
    embed: bool,
    max_downloads: u8,
    auto_update: bool,
    /// The auto-update check already ran this session.
    checked_updates: bool,
    /// Outdated tools wait here until no download is running.
    tool_update_pending: Vec<Tool>,
    /// Browsers installed here (for the sign-in choices).
    browsers: Vec<Browser>,
    /// A sign-in source being tested: what to say while it runs.
    cookie_test: Option<String>,
    cookie_error: Option<String>,
    /// URL to fetch again once a sign-in source works.
    cookie_retry: Option<String>,
    /// When the paste glyph asked eframe for the clipboard; its text comes
    /// back as a Paste event on a later frame.
    paste_pending: Option<Instant>,
    /// Filters the queue; not saved.
    job_query: String,
    settings_tab: SettingsTab,
    /// Tool versions and paths for the updates tab: read when settings
    /// opens or the tools change, never on every frame.
    tool_rows: Option<Vec<ToolRow>>,
    /// "update tools" is asking GitHub which tools are out of date.
    tools_checking: bool,
    /// A newer ytd was installed in place: the restart banner shows it.
    installed_tag: Option<String>,
    /// **later** hides the banner; the update stays installed.
    banner_hidden: bool,
    /// An app update is downloading (only one at a time).
    app_installing: bool,
    /// **restart now** is pausing downloads and saving before relaunch.
    restart: Option<Restart>,
    /// Bumped when a tool install finishes or "update tools" gets its
    /// answer; an auto-update result asked for before that is stale.
    tools_generation: u64,
    /// `tools_generation` when the last auto-update check was sent.
    updates_asked_at: u64,
    /// macOS window glass (torrenter): saved tint, and what is painted now.
    glass_tint: u8,
    glass_applied: bool,
    /// The footer's GitHub and Discord marks, drawn for the current scale.
    brand_marks: Option<BrandMarks>,
    /// The footer's height last frame: toasts sit above it.
    footer_height: f32,
    glass_attempts: u32,
    viewport_fullscreen: bool,
    applied_style: Option<(ThemeId, Option<u8>)>,
    /// `config.json` writes sent to the worker and not done yet: quitting
    /// waits for them.
    pending_saves: Arc<AtomicUsize>,
}

impl GuiApp {
    fn new(cc: &eframe::CreationContext<'_>) -> Self {
        let (tx, commands) = mpsc::channel();
        let (events_tx, events) = mpsc::channel();
        let ctx = cc.egui_ctx.clone();
        std::thread::Builder::new()
            .name("ytd-worker".into())
            .spawn(move || worker_loop(commands, events_tx, ctx))
            .expect("failed to start worker thread");

        let cfg = config::load_config();
        let theme_id = ThemeId::from_config(cfg.theme.as_deref());
        let max_downloads = cfg.max_downloads.unwrap_or(DEFAULT_MAX_DOWNLOADS);
        let session = Session::open(config::jobs_path(), max_downloads);
        let mut app = Self {
            theme: theme_id,
            session,
            tx,
            events,
            tools_state: ToolsState::Checking,
            tools_background: false,
            url: String::new(),
            fetch_seq: 0,
            fetch: Fetch::Idle,
            draft: None,
            toasts: Vec::new(),
            toast_seq: 0,
            show_settings: false,
            download_dir: cfg.download_dir(),
            embed: cfg.embed(),
            max_downloads: crate::slots::clamp_max_downloads(max_downloads),
            auto_update: cfg.auto_update,
            checked_updates: false,
            tool_update_pending: Vec::new(),
            browsers: cookies::detect(),
            cookie_test: None,
            cookie_error: None,
            cookie_retry: None,
            paste_pending: None,
            job_query: String::new(),
            settings_tab: SettingsTab::default(),
            tool_rows: None,
            tools_checking: false,
            installed_tag: None,
            banner_hidden: false,
            app_installing: false,
            restart: None,
            tools_generation: 0,
            updates_asked_at: 0,
            glass_tint: initial_glass_tint(cfg.glass_tint),
            glass_applied: false,
            brand_marks: None,
            footer_height: 0.0,
            glass_attempts: 0,
            viewport_fullscreen: false,
            applied_style: None,
            pending_saves: Arc::new(AtomicUsize::new(0)),
        };
        if let Hydrate::Corrupt(error) = app.session.hydrate() {
            app.toast_fail(format!("saved list was unreadable and was reset: {error}"));
        }
        app.setup_tools(None);
        app
    }

    fn palette(&self) -> Theme {
        theme(self.theme)
    }

    /// The alpha the window glass paints surfaces with: macOS only, 100% in
    /// fullscreen. `None` elsewhere (opaque).
    fn paint_tint(&self) -> Option<u8> {
        if cfg!(target_os = "macos") && self.glass_applied {
            Some(config::effective_glass_tint(
                self.glass_tint,
                self.viewport_fullscreen,
            ))
        } else {
            None
        }
    }

    fn surface(&self, color: Color32) -> Color32 {
        surface(color, self.paint_tint())
    }

    fn open_settings(&mut self) {
        self.paste_pending = None;
        self.show_settings = true;
        self.tool_rows = None;
    }

    // ------------------------------------------------------------ toasts

    fn push_toast(
        &mut self,
        text: String,
        fail: bool,
        hold: Option<Duration>,
        progress: Option<Arc<JobSnapshot>>,
    ) {
        self.toast_seq += 1;
        self.toasts.push(Toast {
            id: self.toast_seq,
            text,
            fail,
            expires_at: hold.map(|d| Instant::now() + d),
            progress,
        });
    }

    fn toast(&mut self, text: impl Into<String>) {
        self.push_toast(text.into(), false, Some(Duration::from_secs(4)), None);
    }

    fn job_url(&self, id: u64) -> Option<String> {
        self.session
            .jobs()
            .into_iter()
            .find(|job| job.id == id)
            .map(|job| job.request.url)
    }

    fn toast_fail(&mut self, text: impl Into<String>) {
        self.push_toast(text.into(), true, Some(Duration::from_secs(8)), None);
    }

    // ------------------------------------------------------------- tools

    /// Install missing tools, or re-install `update`'s tools, with one
    /// loader toast per tool.
    fn setup_tools(&mut self, update: Option<Vec<Tool>>) {
        let is_update = update.is_some();
        let wanted: Vec<Tool> = match update {
            Some(list) => list,
            None => tools::missing()
                .into_iter()
                .filter(|tool| tools::can_install(*tool))
                .collect(),
        };
        if wanted.is_empty() {
            match tools::resolve() {
                Ok(paths) => self.tools_ready(paths, false),
                Err(error) => self.tools_state = ToolsState::Failed(format!("{error:#}")),
            }
            return;
        }
        let progress: Vec<(Tool, Arc<JobSnapshot>)> = wanted
            .iter()
            .map(|tool| (*tool, Arc::new(JobSnapshot::default())))
            .collect();
        // A missing tool with a usable fallback (ffmpeg on PATH while ytd's
        // own is not installed yet) need not hold the app: run with the
        // fallback and install in the background.
        let background = !is_update && tools::resolve().is_ok();
        if background {
            if let Ok(paths) = tools::resolve() {
                self.tools_ready(paths, false);
            }
        }
        let verb = if is_update { "updating" } else { "installing" };
        for (tool, snap) in &progress {
            snap.set_status(progress::STARTING);
            self.push_toast(
                format!("{verb} {}…", tool.key()),
                false,
                None,
                Some(Arc::clone(snap)),
            );
        }
        if background {
            self.tools_background = true;
        } else {
            self.tools_state = ToolsState::Installing;
        }
        let _ = self.tx.send(WorkerCmd::Tools {
            update: is_update,
            progress,
        });
    }

    /// An install is running, in front or in the background: a second one
    /// would write the same files.
    fn tools_installing(&self) -> bool {
        matches!(self.tools_state, ToolsState::Installing) || self.tools_background
    }

    fn tools_ready(&mut self, paths: ToolPaths, announce: bool) {
        if paths.deno.is_none() {
            self.toast_fail("deno not found: some YouTube formats may be missing");
        }
        self.session.set_tools(paths);
        self.tools_state = ToolsState::Ready;
        if announce {
            self.toast("tools ready");
        }
        if self.auto_update && !self.checked_updates {
            self.check_updates();
        }
    }

    // ------------------------------------------------------- auto-update

    fn check_updates(&mut self) {
        self.checked_updates = true;
        self.updates_asked_at = self.tools_generation;
        let _ = self.tx.send(WorkerCmd::CheckUpdates);
    }

    fn set_auto_update(&mut self, on: bool) {
        self.auto_update = on;
        self.save_config(move |cfg| cfg.auto_update = on);
        if on && matches!(self.tools_state, ToolsState::Ready) {
            self.toast("checking for updates…");
            self.check_updates();
        }
    }

    fn on_updates_checked(
        &mut self,
        app: Result<Option<AvailableUpdate>, String>,
        stale: Vec<Tool>,
        can_install: bool,
    ) {
        match app {
            // Already on disk (VERSION stays old until restart): show the
            // banner again instead of installing it twice.
            Ok(Some(available))
                if self.installed_tag.as_deref() == Some(available.tag.as_str()) =>
            {
                self.banner_hidden = false;
            }
            Ok(Some(_)) if self.app_installing => {}
            // A translocated or read-only install can't replace itself.
            Ok(Some(available)) if !can_install => self.push_toast(
                format!(
                    "ytd {} is available: github.com/{}/releases",
                    available.tag,
                    update::REPO
                ),
                false,
                Some(Duration::from_secs(15)),
                None,
            ),
            // Installed in place, `.app` included (torrenter's flow): a
            // loader toast while it downloads, then the restart banner.
            Ok(Some(available)) => {
                self.app_installing = true;
                let snapshot = Arc::new(JobSnapshot::default());
                snapshot.set_status(progress::STARTING);
                self.push_toast(
                    format!("{INSTALLING_UPDATE}{}…", available.tag),
                    false,
                    None,
                    Some(Arc::clone(&snapshot)),
                );
                let _ = self.tx.send(WorkerCmd::InstallApp {
                    update: available,
                    snapshot,
                });
            }
            Ok(None) => {}
            Err(error) => self.toast_fail(format!("update check failed: {error}")),
        }
        // Drop a tools list that an install or "update tools" made stale
        // while this check ran, or the same tools would download twice.
        let current = self.updates_asked_at == self.tools_generation
            && !self.tools_checking
            && !self.tools_installing();
        if !stale.is_empty() && current {
            self.tool_update_pending = stale;
        }
    }

    // ------------------------------------------------------- sign-in

    /// Test `source` on `url` (the video that was refused, or a short
    /// public one); it is saved only if YouTube accepts it.
    fn start_cookie_test(&mut self, source: CookieSource, url: String, retry: bool) {
        let Some(tools) = self.session.tools() else {
            self.toast_fail("tools are not ready yet");
            return;
        };
        self.cookie_error = None;
        self.cookie_test = Some(format!("checking {}…", source.usage()));
        self.cookie_retry = retry.then(|| url.clone());
        let _ = self.tx.send(WorkerCmd::TestCookies { source, url, tools });
    }

    fn apply_cookies(&mut self, source: Option<CookieSource>) {
        let saved = source.clone();
        self.save_config(move |cfg| cfg.cookies = saved);
        if let Some(mut tools) = self.session.tools() {
            tools.cookies = source;
            self.session.set_tools(tools);
        }
    }

    fn drain_events(&mut self, ctx: &egui::Context) {
        while let Ok(event) = self.events.try_recv() {
            match event {
                WorkerEvent::ToolsDone(result) => {
                    self.tools_generation += 1;
                    self.tool_rows = None;
                    self.toasts.retain(|toast| toast.progress.is_none());
                    let background = std::mem::take(&mut self.tools_background);
                    match result {
                        Ok(paths) => self.tools_ready(paths, !background),
                        Err(error) => {
                            // With a fallback in use, say which one runs.
                            let fallback = tools::locate(Tool::Ffmpeg)
                                .filter(|path| background && !path.starts_with(config::tools_dir()))
                                .map(|path| format!(" · using {} for now", path.display()))
                                .unwrap_or_default();
                            self.toast_fail(format!("{error}{fallback}"));
                            // An update that failed leaves the old tools in place.
                            match tools::resolve() {
                                Ok(paths) => self.tools_ready(paths, false),
                                Err(_) => self.tools_state = ToolsState::Failed(error),
                            }
                        }
                    }
                }
                WorkerEvent::ToolsChecked(result) => {
                    self.tools_checking = false;
                    self.toasts.retain(|toast| toast.text != CHECKING_TOOLS);
                    match result {
                        Ok(wanted) => {
                            // This check is newer than anything auto-update
                            // queued (or will report) from before it.
                            self.tools_generation += 1;
                            self.tool_update_pending.clear();
                            if wanted.is_empty() {
                                self.toast("tools are up to date");
                            } else if self.tools_installing() {
                                // Two installs would write the same files.
                                self.toast("tools are already updating");
                            } else if self.session.any_running() {
                                // A download started while GitHub answered:
                                // a running yt-dlp must not be replaced.
                                self.tool_update_pending = wanted;
                                self.toast("tools will update when downloads finish");
                            } else {
                                self.setup_tools(Some(wanted));
                            }
                        }
                        Err(error) => {
                            self.toast_fail(format!("could not check for tool updates: {error}"))
                        }
                    }
                }
                WorkerEvent::Info { seq, url, result } if seq == self.fetch_seq => match result {
                    Ok(info) => self.show_info(seq, url, info),
                    Err(error) if cookies::youtube_wants_sign_in(&url, &error) => {
                        self.cookie_error = None;
                        self.fetch = Fetch::SignIn { url };
                    }
                    Err(error) => self.fetch = Fetch::Failed(error),
                },
                WorkerEvent::Thumb { seq, result } => {
                    if let Some(draft) = self.draft.as_mut().filter(|draft| draft.seq == seq) {
                        match result {
                            Ok(image) => {
                                draft.thumb = Some(ctx.load_texture(
                                    "thumbnail",
                                    image,
                                    egui::TextureOptions::LINEAR,
                                ));
                                draft.thumb_state = ThumbState::Loaded;
                            }
                            Err(_) => draft.thumb_state = ThumbState::Missing,
                        }
                    }
                }
                WorkerEvent::UpdatesChecked {
                    app,
                    tools,
                    can_install,
                } => {
                    let asked = self
                        .toasts
                        .iter()
                        .any(|t| t.text == "checking for updates…");
                    self.toasts
                        .retain(|toast| toast.text != "checking for updates…");
                    if asked && matches!(app, Ok(None)) && tools.is_empty() {
                        self.toast("ytd and its tools are up to date");
                    }
                    self.on_updates_checked(app, tools, can_install);
                }
                WorkerEvent::AppInstalled(Ok(tag)) => {
                    self.app_installing = false;
                    self.toasts
                        .retain(|toast| !toast.text.starts_with(INSTALLING_UPDATE));
                    self.installed_tag = Some(tag);
                    self.banner_hidden = false;
                }
                WorkerEvent::CookiesTested {
                    source,
                    tested,
                    result,
                } => {
                    self.cookie_test = None;
                    match result {
                        Ok(info) => {
                            self.cookie_error = None;
                            self.toast(format!("using {}", source.usage()));
                            self.apply_cookies(Some(source));
                            // Retry the refused video, unless the user has moved
                            // on since. When the test ran on that video, show
                            // its info instead of fetching again, which would
                            // read the browser's cookies (and on macOS prompt
                            // for the keychain) a second time.
                            let refused = match &self.fetch {
                                Fetch::SignIn { url } => Some(url.clone()),
                                _ => None,
                            };
                            let retry = self.cookie_retry.take();
                            if let Some(url) = refused {
                                if retry.as_deref() == Some(url.as_str()) && tested == url {
                                    self.fetch_seq += 1;
                                    self.show_info(self.fetch_seq, url, info);
                                } else {
                                    // Not through the box: it may hold a newer link.
                                    self.start_fetch(url);
                                }
                            }
                        }
                        Err(reason) => self.cookie_error = Some(reason),
                    }
                }
                WorkerEvent::ConfigSaved(Err(error)) => {
                    self.toast_fail(format!("could not save settings: {error}"))
                }
                WorkerEvent::ConfigSaved(Ok(())) => {}
                WorkerEvent::AppInstalled(Err(error)) => {
                    self.app_installing = false;
                    self.toasts
                        .retain(|toast| !toast.text.starts_with(INSTALLING_UPDATE));
                    self.toast_fail(format!(
                        "update failed: {error} (get it from github.com/{}/releases)",
                        update::REPO
                    ));
                }
                // A newer fetch replaced this one.
                WorkerEvent::Info { .. } => {}
            }
        }
        for event in self.session.drain_events() {
            match event {
                SessionEvent::Finished { title, .. } => self.toast(format!("saved {title}")),
                SessionEvent::Failed { id, title, error }
                    if self.job_url(id).is_some_and(|url| cookies::youtube_wants_sign_in(&url, &error)) =>
                {
                    self.toast_fail(format!(
                        "{title}: YouTube wants a signed-in browser. Choose one in settings → YouTube sign-in, then restart the download."
                    ))
                }
                SessionEvent::Failed { title, error, .. } => {
                    self.toast_fail(format!("{title}: {error}"))
                }
            }
        }
        let now = Instant::now();
        self.toasts.retain(|toast| {
            let expired = toast.expires_at.is_some_and(|at| at <= now);
            let installed = toast
                .progress
                .as_ref()
                .is_some_and(|snap| snap.is_finished());
            !expired && !installed
        });
    }

    // ---------------------------------------------------------------- UI

    /// The thin bar along the bottom: where to report a problem or talk
    /// about ytd, as GitHub and Discord links with their marks.
    fn footer(&mut self, ui: &mut egui::Ui) {
        let palette = self.palette();
        let full = ui.max_rect().expand2(egui::vec2(14.0, 5.0));
        // The same thin rule the top bar has under it.
        let rule = ui.visuals().widgets.noninteractive.bg_stroke;
        ui.painter()
            .hline(full.x_range(), full.top() + rule.width / 2.0, rule);
        let px = (FOOTER_MARK * ui.ctx().pixels_per_point()).round().max(1.0) as u32;
        if self.brand_marks.as_ref().map(|marks| marks.px) != Some(px) {
            self.brand_marks = Some(BrandMarks::new(ui.ctx(), px));
        }
        let Some(marks) = &self.brand_marks else {
            return;
        };
        let issues = format!("https://github.com/{}/issues", update::REPO);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            footer_link(ui, palette, &marks.discord, "Discord", DISCORD_URL);
            footer_link(ui, palette, &marks.github, "GitHub", &issues);
            ui.add_space(8.0);
            glass_text(
                ui,
                "facing an issue? report it on GitHub, or talk about it on Discord",
                11.0,
                palette.dim,
                Sense::hover(),
            );
        });
    }

    fn top_bar(&mut self, ui: &mut egui::Ui) {
        let palette = self.palette();
        ui.horizontal(|ui| {
            // "ytd" goes back to the main page; the cog only opens
            // settings (torrenter: the header never changes).
            if title_lockup(ui, palette) {
                self.show_settings = false;
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if settings_cog(ui, palette, self.show_settings).clicked() {
                    self.open_settings();
                }
                ui.add_space(4.0);
                if labeled_switch(ui, "auto-update", self.auto_update, palette)
                    .on_hover_text(
                        "update ytd and its tools (yt-dlp, ffmpeg, deno) from GitHub Releases",
                    )
                    .clicked()
                {
                    self.set_auto_update(!self.auto_update);
                }
                ui.add_space(8.0);
                match &self.tools_state {
                    ToolsState::Ready => {
                        tick(ui, palette.dim).on_hover_text("tools ready");
                    }
                    ToolsState::Checking => {
                        glass_label(ui, "checking tools…", 12.0, palette.dim);
                    }
                    ToolsState::Installing => {
                        glass_label(ui, "setting up tools…", 12.0, palette.dim);
                    }
                    ToolsState::Failed(_) => {
                        glass_label(ui, "tools missing", 12.0, palette.fail);
                    }
                }
            });
        });
    }

    /// torrenter's banner after an in-place update: the new binary is on
    /// disk and runs from the next start. **restart now** pauses downloads
    /// (they come back paused), saves, and starts the new version.
    fn restart_banner(&mut self, ui: &mut egui::Ui) {
        let Some(tag) = self.installed_tag.clone() else {
            return;
        };
        if self.banner_hidden {
            return;
        }
        let restarting = self.restart.is_some();
        let palette = self.palette();
        let fill =
            Color32::from_rgba_unmultiplied(palette.fg.r(), palette.fg.g(), palette.fg.b(), 18);
        egui::Frame::NONE
            .fill(fill)
            .stroke(Stroke::new(1.0_f32, palette.dim))
            .inner_margin(egui::Margin::symmetric(10, 6))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    let text = if restarting {
                        format!("restarting into {tag}…")
                    } else {
                        format!("{tag} is on disk  ·  restart to run it")
                    };
                    glass_label(ui, text, 13.0, palette.fg);
                    if restarting {
                        return;
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui
                            .button(RichText::new("later").size(12.0).color(palette.dim))
                            .clicked()
                        {
                            self.banner_hidden = true;
                        }
                        if ui
                            .button(RichText::new("restart now").size(12.0).color(palette.fg))
                            .clicked()
                        {
                            self.begin_restart();
                        }
                    });
                });
            });
        ui.add_space(8.0);
    }

    /// Pause running downloads; [`Self::step_restart`] relaunches once their
    /// processes ended and the queue is saved. Nothing waits on this thread.
    fn begin_restart(&mut self) {
        self.restart = Some(Restart {
            paused: Vec::new(),
            jobs_until: Instant::now() + RESTART_JOBS_WAIT,
        });
        self.pause_for_restart();
    }

    /// Pause every active job not paused yet, remembering it so a failed
    /// relaunch can resume it. Runs every restart frame: a download queued
    /// or resumed meanwhile must not be left running when the process exits.
    fn pause_for_restart(&mut self) {
        let Some(restart) = self.restart.as_mut() else {
            return;
        };
        for job in self.session.jobs() {
            if job.snapshot.is_active() && !job.snapshot.is_paused() {
                let _ = self.session.toggle_pause(job.id);
                if !restart.paused.contains(&job.id) {
                    restart.paused.push(job.id);
                }
            }
        }
    }

    /// One frame of a restart: wait (without blocking) for paused downloads
    /// to stop and settings to finish saving, then save the queue and
    /// relaunch. If the relaunch fails, the downloads it paused resume.
    fn step_restart(&mut self) {
        self.pause_for_restart();
        let Some(restart) = &self.restart else {
            return;
        };
        let now = Instant::now();
        if self.session.any_running() && now < restart.jobs_until {
            return;
        }
        if self.pending_saves.load(Ordering::SeqCst) > 0
            && now < restart.jobs_until + RESTART_SAVES_WAIT
        {
            return;
        }
        self.session.persist(true);
        let Some(restart) = self.restart.take() else {
            return;
        };
        // A download whose process tree outlived the wait would keep writing
        // beside the new version (on macOS as a child of the same process).
        let result = if self.session.any_running() {
            Err(anyhow::anyhow!(
                "a download did not stop in time, try again"
            ))
        } else {
            update::relaunch()
        };
        if let Err(error) = result {
            for id in restart.paused {
                let _ = self.session.toggle_pause(id);
            }
            self.toast_fail(format!("could not restart: {error:#} (downloads resumed)"));
        }
    }

    fn tools_banner(&mut self, ui: &mut egui::Ui) {
        let palette = self.palette();
        let ToolsState::Failed(error) = &self.tools_state else {
            return;
        };
        let error = error.clone();
        egui::Frame::NONE
            .fill(card_fill(palette.row))
            .stroke(Stroke::new(1.0_f32, palette.fail))
            .corner_radius(8)
            .inner_margin(10)
            .show(ui, |ui| {
                ui.label(RichText::new(error).color(palette.fail));
                if ui.button("retry").clicked() {
                    self.setup_tools(None);
                }
            });
        ui.add_space(6.0);
    }

    /// Write a change to `config.json` on the worker: the GUI thread does no
    /// file I/O. A failure comes back as a toast.
    fn save_config(&self, change: impl FnOnce(&mut config::AppConfig) + Send + 'static) {
        self.pending_saves.fetch_add(1, Ordering::SeqCst);
        let sent = self.tx.send(WorkerCmd::EditConfig {
            change: Box::new(change),
            pending: Arc::clone(&self.pending_saves),
        });
        if sent.is_err() {
            self.pending_saves.fetch_sub(1, Ordering::SeqCst);
        }
    }

    fn toasts_ui(&mut self, ctx: &egui::Context) {
        if self.toasts.is_empty() {
            return;
        }
        let palette = self.palette();
        let mut clicked = None;
        egui::Area::new(egui::Id::new("toasts"))
            .anchor(
                egui::Align2::RIGHT_BOTTOM,
                [-16.0, -16.0 - self.footer_height],
            )
            .order(egui::Order::Foreground)
            .show(ctx, |ui| {
                ui.set_max_width(380.0);
                ui.with_layout(egui::Layout::top_down(egui::Align::RIGHT), |ui| {
                    ui.spacing_mut().item_spacing.y = 6.0;
                    for toast in self.toasts.iter().rev().take(6) {
                        let fill = Color32::from_rgba_unmultiplied(
                            palette.row.r(),
                            palette.row.g(),
                            palette.row.b(),
                            235,
                        );
                        let color = if toast.fail {
                            palette.fail
                        } else {
                            palette.dim
                        };
                        let response = egui::Frame::NONE
                            .fill(fill)
                            .stroke(Stroke::new(1.0_f32, color))
                            .corner_radius(6)
                            .inner_margin(egui::Margin::symmetric(10, 8))
                            .show(ui, |ui| {
                                ui.set_max_width(360.0);
                                let label = ui.add(
                                    egui::Label::new(
                                        RichText::new(&toast.text).size(12.0).color(color),
                                    )
                                    .wrap(),
                                );
                                if let Some(snapshot) = &toast.progress {
                                    ui.add_space(4.0);
                                    paint_progress(
                                        ui,
                                        palette.fg,
                                        palette.row_alt,
                                        snapshot_fraction(snapshot),
                                        Some(label.rect.width().max(220.0)),
                                    );
                                    let downloaded = snapshot.downloaded.load(Ordering::Relaxed);
                                    let total = snapshot.total.load(Ordering::Relaxed);
                                    let detail = if total > 0 {
                                        format!(
                                            "{} {} / {}",
                                            snapshot.status(),
                                            format_size(downloaded),
                                            format_size(total)
                                        )
                                    } else if downloaded > 0 {
                                        // No length from the server: the size so far.
                                        format!("{} {}", snapshot.status(), format_size(downloaded))
                                    } else {
                                        snapshot.status()
                                    };
                                    ui.label(RichText::new(detail).size(11.0).color(palette.dim));
                                }
                            })
                            .response;
                        if toast.progress.is_none() && response.interact(Sense::click()).clicked() {
                            clicked = Some(toast.id);
                        }
                    }
                });
            });
        if let Some(id) = clicked {
            self.toasts.retain(|toast| toast.id != id);
        }
    }
}

impl eframe::App for GuiApp {
    /// The window glass shows through a transparent clear (macOS only).
    #[cfg(target_os = "macos")]
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        crate::glass::clear_color()
    }

    fn update(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        // The window may not be ready on the first frame: try again for a
        // while, and paint opaque until the blur is in place.
        if !self.glass_applied && self.glass_attempts < GLASS_ATTEMPTS {
            self.glass_attempts += 1;
            self.glass_applied = crate::glass::apply(frame);
        }
        self.viewport_fullscreen = ctx.input(|input| input.viewport().fullscreen == Some(true));
        let style = (self.theme, self.paint_tint());
        if self.applied_style != Some(style) {
            apply_theme(ctx, self.palette(), style.1);
            self.applied_style = Some(style);
        }
        self.drain_events(ctx);
        self.step_restart();
        self.session.persist(false);
        // Outdated tools found by auto-update (or by "update tools" during a
        // download): replace them once idle, and not while a check runs.
        if !self.tool_update_pending.is_empty()
            && matches!(self.tools_state, ToolsState::Ready)
            && !self.tools_background
            && !self.tools_checking
            && !self.session.any_running()
        {
            let stale = std::mem::take(&mut self.tool_update_pending);
            self.setup_tools(Some(stale));
        }

        let bg = self.surface(self.palette().bg);
        egui::TopBottomPanel::top("top")
            .frame(
                egui::Frame::NONE
                    .fill(bg)
                    .inner_margin(egui::Margin::symmetric(14, 10)),
            )
            .show(ctx, |ui| {
                self.top_bar(ui);
                // Inner pages keep only the title bar (torrenter).
                if !self.show_settings {
                    ui.add_space(GUTTER);
                    self.url_row(ui);
                    ui.add_space(GUTTER / 2.0);
                    self.folder_row(ui);
                }
            });
        let footer = egui::TopBottomPanel::bottom("footer")
            .show_separator_line(false)
            .frame(
                egui::Frame::NONE
                    .fill(bg)
                    .inner_margin(egui::Margin::symmetric(14, 5)),
            )
            .show(ctx, |ui| self.footer(ui));
        self.footer_height = footer.response.rect.height();
        egui::CentralPanel::default()
            .frame(
                egui::Frame::NONE
                    .fill(bg)
                    .inner_margin(egui::Margin::symmetric(14, 6)),
            )
            .show(ctx, |ui| {
                ui.add_space(10.0);
                self.restart_banner(ui);
                if self.show_settings {
                    self.settings_page(ui);
                    return;
                }
                self.tools_banner(ui);
                self.fetch_area(ui);
                ui.add_space(8.0);
                self.queue_ui(ui);
            });
        self.toasts_ui(ctx);

        let busy = self.session.any_active()
            || self.restart.is_some()
            || !self.toasts.is_empty()
            || matches!(self.fetch, Fetch::Loading)
            || self.tools_background
            || matches!(
                self.tools_state,
                ToolsState::Installing | ToolsState::Checking
            );
        ctx.request_repaint_after(if busy {
            Duration::from_millis(200)
        } else {
            Duration::from_secs(1)
        });
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.save_for_exit();
    }
}

impl GuiApp {
    /// Before quitting or relaunching: pause running jobs and wait for
    /// their yt-dlp/ffmpeg trees to end, so nothing keeps writing after the
    /// window is gone. They come back paused next time.
    fn save_for_exit(&mut self) {
        self.session.shutdown(Duration::from_secs(5));
        self.session.persist(true);
        // A setting picked just before quitting is still being written.
        let deadline = Instant::now() + Duration::from_secs(2);
        while self.pending_saves.load(Ordering::SeqCst) > 0 && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}
