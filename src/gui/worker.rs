use super::*;

pub(super) const THUMB_MAX_BYTES: usize = 8 * 1024 * 1024;
/// One change to `config.json`, run on the worker.
pub(super) type ConfigEdit = Box<dyn FnOnce(&mut config::AppConfig) + Send>;

pub(super) enum WorkerCmd {
    /// Install what is missing, or (`update: true`) re-install exactly the
    /// tools listed in `progress`.
    Tools {
        update: bool,
        progress: Vec<(Tool, Arc<JobSnapshot>)>,
    },
    Fetch {
        seq: u64,
        url: String,
        tools: ToolPaths,
    },
    Thumb {
        seq: u64,
        url: String,
    },
    /// Auto-update: look for a newer ytd release and outdated tools.
    CheckUpdates,
    /// "update tools" was pressed: which tools need installing?
    CheckTools,
    InstallApp {
        update: AvailableUpdate,
        snapshot: Arc<JobSnapshot>,
    },
    /// Try a YouTube sign-in source on `url` before saving it.
    TestCookies {
        source: CookieSource,
        url: String,
        tools: ToolPaths,
    },
    /// Change `config.json` off the GUI thread; `pending` drops by one when
    /// the write is done.
    EditConfig {
        change: ConfigEdit,
        pending: Arc<AtomicUsize>,
    },
}

pub(super) enum WorkerEvent {
    ToolsDone(Result<ToolPaths, String>),
    /// The tools "update tools" should install; empty when all are current.
    ToolsChecked(Result<Vec<Tool>, String>),
    UpdatesChecked {
        app: Result<Option<AvailableUpdate>, String>,
        tools: Vec<Tool>,
        /// This install can replace its own binary (else only announce).
        can_install: bool,
    },
    AppInstalled(Result<String, String>),
    CookiesTested {
        source: CookieSource,
        /// The link the test ran on, and that video's info.
        tested: String,
        result: Result<VideoInfo, String>,
    },
    /// A `config.json` write from the worker finished.
    ConfigSaved(Result<(), String>),
    Info {
        seq: u64,
        /// The URL this info is for: the text box may have changed since.
        url: String,
        result: Result<VideoInfo, String>,
    },
    Thumb {
        seq: u64,
        result: Result<egui::ColorImage, String>,
    },
}

pub(super) fn worker_loop(
    commands: Receiver<WorkerCmd>,
    events: Sender<WorkerEvent>,
    ctx: egui::Context,
) {
    let Ok(runtime) = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
    else {
        return;
    };
    while let Ok(command) = commands.recv() {
        // Config writes run here, one at a time in the order they were sent:
        // two quick changes to one setting must not land out of order.
        let command = match command {
            WorkerCmd::EditConfig { change, pending } => {
                let result = config::edit_config(change)
                    .map(|_| ())
                    .map_err(|e| format!("{e:#}"));
                pending.fetch_sub(1, Ordering::SeqCst);
                let _ = events.send(WorkerEvent::ConfigSaved(result));
                ctx.request_repaint();
                continue;
            }
            other => other,
        };
        let events = events.clone();
        let ctx = ctx.clone();
        runtime.spawn(async move {
            let event = match command {
                WorkerCmd::Tools { update, progress } => {
                    let handle_for = |tool: Tool| {
                        progress
                            .iter()
                            .find(|(t, _)| *t == tool)
                            .map(|(_, snap)| ProgressHandle::gui(Arc::clone(snap)))
                            .unwrap_or(ProgressHandle::Hidden)
                    };
                    let result = if update {
                        let wanted: Vec<Tool> = progress.iter().map(|(t, _)| *t).collect();
                        tools::update_tools(&wanted, handle_for).await
                    } else {
                        tools::install_missing(handle_for).await
                    };
                    WorkerEvent::ToolsDone(result.map_err(|e| format!("{e:#}")))
                }
                WorkerCmd::Fetch { seq, url, tools } => {
                    let result = ytdlp::fetch_info(&tools, &url)
                        .await
                        .map_err(|e| format!("{e:#}"));
                    WorkerEvent::Info { seq, url, result }
                }
                WorkerCmd::Thumb { seq, url } => WorkerEvent::Thumb {
                    seq,
                    result: fetch_thumbnail(&url).await.map_err(|e| format!("{e:#}")),
                },
                WorkerCmd::CheckUpdates => WorkerEvent::UpdatesChecked {
                    app: update::check(AppKind::Gui)
                        .await
                        .map_err(|e| format!("{e:#}")),
                    // A failed tool check is not worth a toast: retried next launch.
                    tools: tools::outdated().await.unwrap_or_default(),
                    can_install: update::can_self_replace(),
                },
                WorkerCmd::CheckTools => WorkerEvent::ToolsChecked(
                    tools::needing_update().await.map_err(|e| format!("{e:#}")),
                ),
                WorkerCmd::TestCookies { source, url, tools } => {
                    let result = ytdlp::test_cookies(&tools, &source, &url).await;
                    let tested = ytdlp::cookie_test_url(&url).to_string();
                    WorkerEvent::CookiesTested {
                        source,
                        tested,
                        result,
                    }
                }
                // Handled in order before spawning, above.
                WorkerCmd::EditConfig { .. } => return,
                WorkerCmd::InstallApp {
                    update: available,
                    snapshot,
                } => {
                    let progress = ProgressHandle::gui(Arc::clone(&snapshot));
                    let result = update::install(&available, AppKind::Gui, &progress).await;
                    snapshot.mark_finished();
                    WorkerEvent::AppInstalled(
                        result
                            .map(|()| available.tag.clone())
                            .map_err(|e| format!("{e:#}")),
                    )
                }
            };
            let _ = events.send(event);
            ctx.request_repaint();
        });
    }
}

async fn fetch_thumbnail(url: &str) -> anyhow::Result<egui::ColorImage> {
    let client = tools::http_client()?;
    let response = client.get(url).send().await?.error_for_status()?;
    let bytes = response.bytes().await?;
    if bytes.len() > THUMB_MAX_BYTES {
        anyhow::bail!("thumbnail too large");
    }
    let image = tokio::task::spawn_blocking(move || image::load_from_memory(&bytes))
        .await??
        .to_rgba8();
    let size = [image.width() as usize, image.height() as usize];
    Ok(egui::ColorImage::from_rgba_unmultiplied(
        size,
        image.as_raw(),
    ))
}

// ----------------------------------------------------------------- state
