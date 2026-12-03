//! The external programs ytd drives: yt-dlp (extraction and download),
//! ffmpeg/ffprobe (merge, mp3, trim) and deno (the JS runtime yt-dlp needs to
//! solve YouTube's player).
//!
//! Lookup order: our `tools/` folder, then PATH. ffmpeg counts as missing
//! until ytd has its own copy (`wants_own`), so every install trims and merges
//! with the same build; one on PATH is only used if that install fails.
//! Missing tools are installed
//! from their publishers' GitHub releases only: the download URL must sit
//! under `https://github.com/<repo>/releases/download/`, the size is capped,
//! and the SHA-256 from the release's checksum file must match before the
//! file is moved into place.

use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{bail, Context, Result};
use futures_util::StreamExt;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use tokio::io::AsyncWriteExt;

use crate::config::{self, ToolRecord};
use crate::progress::{ProgressHandle, DOWNLOADING, EXTRACTING, VERIFYING};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Tool {
    YtDlp,
    Ffmpeg,
    Deno,
}

impl Tool {
    pub const ALL: [Tool; 3] = [Tool::YtDlp, Tool::Ffmpeg, Tool::Deno];

    pub fn key(self) -> &'static str {
        match self {
            Tool::YtDlp => "yt-dlp",
            Tool::Ffmpeg => "ffmpeg",
            Tool::Deno => "deno",
        }
    }

    pub fn exe_name(self) -> String {
        exe(self.key())
    }
}

fn exe(stem: &str) -> String {
    if cfg!(windows) {
        format!("{stem}.exe")
    } else {
        stem.to_string()
    }
}

/// Where each tool is. `deno` is optional: without it yt-dlp still works for
/// some formats, so ytd warns instead of refusing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ToolPaths {
    pub ytdlp: PathBuf,
    pub ffmpeg: PathBuf,
    pub deno: Option<PathBuf>,
    /// YouTube sign-in for every yt-dlp call, when the user chose one.
    pub cookies: Option<crate::cookies::CookieSource>,
}

impl ToolPaths {
    /// yt-dlp's `--ffmpeg-location` takes the folder holding ffmpeg and ffprobe.
    pub fn ffmpeg_dir(&self) -> PathBuf {
        self.ffmpeg
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| self.ffmpeg.clone())
    }
}

/// Find an executable on PATH.
pub fn which(exe_name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .map(|dir| dir.join(exe_name))
        .find(|candidate| candidate.is_file())
}

/// Homebrew's bin folders. An app opened from Finder, the Dock or Spotlight
/// gets launchd's minimal PATH, which has neither.
const MACOS_EXTRA_DIRS: [&str; 2] = ["/opt/homebrew/bin", "/usr/local/bin"];

pub fn locate(tool: Tool) -> Option<PathBuf> {
    let local = config::tools_dir().join(tool.exe_name());
    if local.is_file() {
        return Some(local);
    }
    which(&tool.exe_name()).or_else(|| {
        if !cfg!(target_os = "macos") {
            return None;
        }
        MACOS_EXTRA_DIRS
            .iter()
            .map(|dir| Path::new(dir).join(tool.exe_name()))
            .find(|candidate| candidate.is_file())
    })
}

/// Tools ytd installs its own copy of even when one is on PATH: ffmpeg, so
/// trims and merges run on the build ytd ships everywhere (a Windows PATH
/// held a 2024 snapshot). Only where ytd can install it.
pub fn wants_own(tool: Tool) -> bool {
    tool == Tool::Ffmpeg && can_install(tool)
}

/// Tools that are not installed anywhere we look, plus those ytd wants its
/// own copy of and does not have yet.
pub fn missing() -> Vec<Tool> {
    Tool::ALL
        .into_iter()
        .filter(|tool| {
            let ours = config::tools_dir().join(tool.exe_name()).is_file();
            !ours && (wants_own(*tool) || locate(*tool).is_none())
        })
        .collect()
}

/// All tool paths, or an error naming what is missing.
pub fn resolve() -> Result<ToolPaths> {
    let ytdlp = locate(Tool::YtDlp);
    let ffmpeg = locate(Tool::Ffmpeg);
    match (ytdlp, ffmpeg) {
        (Some(ytdlp), Some(ffmpeg)) => Ok(ToolPaths {
            ytdlp,
            ffmpeg,
            deno: locate(Tool::Deno),
            cookies: config::load_config().cookies,
        }),
        (ytdlp, ffmpeg) => {
            let mut names = Vec::new();
            if ytdlp.is_none() {
                names.push("yt-dlp");
            }
            if ffmpeg.is_none() {
                names.push("ffmpeg");
            }
            bail!(
                "missing tools: {} (run `ytd tools install`)",
                names.join(", ")
            )
        }
    }
}

/// Put before a failed ffmpeg install's cause on macOS: a Homebrew ffmpeg
/// is used as a fallback until ytd's own installs.
const MACOS_FFMPEG_HINT: &str =
    "could not install ytd's ffmpeg (meanwhile, a Homebrew one from `brew install ffmpeg` works as a fallback)";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Archive {
    Raw,
    Zip,
    TarXz,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Sums {
    /// One checksum file for the whole release.
    Combined(&'static str),
    /// `<asset>.sha256sum` beside the asset.
    Sidecar,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Plan {
    repo: &'static str,
    /// A rolling release tag to install from, republished in place (its
    /// version is then the publish date); `None` is the repo's newest
    /// release.
    tag: Option<&'static str>,
    asset: String,
    sums: Sums,
    archive: Archive,
    /// Files to keep, by file name. `Raw` installs the asset as `members[0]`.
    members: Vec<String>,
    max_bytes: u64,
}

const MB: u64 = 1024 * 1024;

fn plan_for(tool: Tool, os: &str, arch: &str) -> Option<Plan> {
    let arm = arch == "aarch64";
    match tool {
        Tool::YtDlp => {
            let asset = match (os, arm) {
                ("windows", false) => "yt-dlp.exe",
                ("windows", true) => "yt-dlp_arm64.exe",
                ("macos", _) => "yt-dlp_macos",
                ("linux", false) => "yt-dlp_linux",
                ("linux", true) => "yt-dlp_linux_aarch64",
                _ => return None,
            };
            Some(Plan {
                repo: "yt-dlp/yt-dlp",
                tag: None,
                asset: asset.to_string(),
                sums: Sums::Combined("SHA2-256SUMS"),
                archive: Archive::Raw,
                members: vec![exe_for(os, "yt-dlp")],
                max_bytes: 200 * MB,
            })
        }
        // macOS: ytd's own static build (danted4/ffmpeg-macos), since
        // FFmpeg-Builds has no macOS. Releases are tagged
        // `<ffmpeg version>-<build>` and carry SHA256SUMS.
        Tool::Ffmpeg if os == "macos" => Some(Plan {
            repo: "danted4/ffmpeg-macos",
            tag: None,
            asset: format!(
                "ffmpeg-{}-apple-darwin.zip",
                if arm { "aarch64" } else { "x86_64" }
            ),
            sums: Sums::Combined("SHA256SUMS"),
            archive: Archive::Zip,
            members: vec![exe_for(os, "ffmpeg"), exe_for(os, "ffprobe")],
            max_bytes: 200 * MB,
        }),
        Tool::Ffmpeg => {
            let (asset, archive) = match (os, arm) {
                ("windows", false) => ("ffmpeg-master-latest-win64-gpl.zip", Archive::Zip),
                ("windows", true) => ("ffmpeg-master-latest-winarm64-gpl.zip", Archive::Zip),
                ("linux", false) => ("ffmpeg-master-latest-linux64-gpl.tar.xz", Archive::TarXz),
                ("linux", true) => ("ffmpeg-master-latest-linuxarm64-gpl.tar.xz", Archive::TarXz),
                _ => return None,
            };
            // The `master-latest` names exist only in the rolling `latest`
            // release. Each daily build first publishes a dated
            // `autobuild-*` release, which is the repo's newest for an hour
            // or more before `latest` is refreshed, so ask for the tag.
            Some(Plan {
                repo: "FFmpeg-Builds/FFmpeg-Builds",
                tag: Some("latest"),
                asset: asset.to_string(),
                sums: Sums::Combined("checksums.sha256"),
                archive,
                members: vec![exe_for(os, "ffmpeg"), exe_for(os, "ffprobe")],
                max_bytes: 600 * MB,
            })
        }
        Tool::Deno => {
            let target = match (os, arm) {
                ("windows", false) => "x86_64-pc-windows-msvc",
                ("windows", true) => "aarch64-pc-windows-msvc",
                ("macos", false) => "x86_64-apple-darwin",
                ("macos", true) => "aarch64-apple-darwin",
                ("linux", false) => "x86_64-unknown-linux-gnu",
                ("linux", true) => "aarch64-unknown-linux-gnu",
                _ => return None,
            };
            Some(Plan {
                repo: "denoland/deno",
                tag: None,
                asset: format!("deno-{target}.zip"),
                sums: Sums::Sidecar,
                archive: Archive::Zip,
                members: vec![exe_for(os, "deno")],
                max_bytes: 300 * MB,
            })
        }
    }
}

pub(crate) fn exe_for(os: &str, stem: &str) -> String {
    if os == "windows" {
        format!("{stem}.exe")
    } else {
        stem.to_string()
    }
}

fn plan(tool: Tool) -> Option<Plan> {
    plan_for(tool, std::env::consts::OS, std::env::consts::ARCH)
}

/// Whether ytd can install this tool on this machine.
pub fn can_install(tool: Tool) -> bool {
    plan(tool).is_some()
}

/// Where release metadata and downloads come from. Tests point both at a
/// local server; production is always GitHub.
#[derive(Clone, Debug)]
pub struct Github {
    pub api: String,
    pub web: String,
}

impl Default for Github {
    fn default() -> Self {
        Self {
            api: "https://api.github.com".to_string(),
            web: "https://github.com".to_string(),
        }
    }
}

#[derive(Debug, Deserialize)]
pub(crate) struct Release {
    pub(crate) tag_name: String,
    #[serde(default)]
    published_at: Option<String>,
    #[serde(default)]
    assets: Vec<Asset>,
}

#[derive(Debug, Deserialize)]
struct Asset {
    name: String,
    browser_download_url: String,
}

/// `GET /repos/<repo>/releases/latest`.
pub(crate) async fn latest_release(
    client: &reqwest::Client,
    github: &Github,
    repo: &str,
) -> Result<Release> {
    fetch_release(client, github, repo, "latest").await
}

/// The release a plan installs from: its tag, or the newest release.
async fn plan_release(client: &reqwest::Client, github: &Github, plan: &Plan) -> Result<Release> {
    fetch_release(client, github, plan.repo, &plan.release_path()).await
}

/// `GET /repos/<repo>/releases/<which>` (`latest` or `tags/<tag>`).
async fn fetch_release(
    client: &reqwest::Client,
    github: &Github,
    repo: &str,
    which: &str,
) -> Result<Release> {
    client
        .get(format!("{}/repos/{}/releases/{}", github.api, repo, which))
        .header("Accept", "application/vnd.github+json")
        .send()
        .await
        .and_then(reqwest::Response::error_for_status)
        .with_context(|| format!("failed to read the latest {repo} release"))?
        .json()
        .await
        .context("unexpected release metadata")
}

impl Plan {
    /// The path under `/repos/<repo>/releases/` that names this plan's release.
    fn release_path(&self) -> String {
        match self.tag {
            Some(tag) => format!("tags/{tag}"),
            None => "latest".into(),
        }
    }
}

/// Tools ytd installed whose publisher has a newer release than the one
/// recorded in `config.json`.
pub async fn outdated() -> Result<Vec<Tool>> {
    let client = http_client()?;
    let github = Github::default();
    let config = config::load_config();
    let mut stale = Vec::new();
    for tool in managed() {
        let (Some(plan), Some(record)) = (plan(tool), config.tools.get(tool.key())) else {
            continue;
        };
        let release = plan_release(&client, &github, &plan).await?;
        if is_stale(tool, &record.version, &release.version_for(&plan)) {
            stale.push(tool);
        }
    }
    Ok(stale)
}

/// What "update tools" installs, checked when it is pressed: tools ytd
/// manages that are missing (any file of the install, such as ffprobe),
/// have no recorded version (nothing to compare with), or are stale by
/// [`is_stale`]. Empty means everything is up to date.
///
/// A tool whose release lookup fails is listed too: its install reports
/// the error, and the other tools still update.
pub async fn needing_update() -> Result<Vec<Tool>> {
    needing_update_with(&http_client()?, &Github::default()).await
}

async fn needing_update_with(client: &reqwest::Client, github: &Github) -> Result<Vec<Tool>> {
    let config = config::load_config();
    let dir = config::tools_dir();
    let mut wanted = Vec::new();
    for tool in managed() {
        let record = config.tools.get(tool.key());
        let needed = match (record, plan(tool)) {
            // A managed tool counts as current only when it is in our folder
            // with all of its files (a PATH copy of a `wants_own` tool, or a
            // missing ffprobe, means install ours).
            (Some(record), Some(plan))
                if plan.members.iter().all(|member| dir.join(member).is_file()) =>
            {
                match plan_release(client, github, &plan).await {
                    Ok(release) => is_stale(tool, &record.version, &release.version_for(&plan)),
                    Err(_) => true,
                }
            }
            _ => true,
        };
        if needed {
            wanted.push(tool);
        }
    }
    Ok(wanted)
}

/// FFmpeg-Builds (Windows, Linux) republishes every day under a rolling tag
/// (its "version" is the publish date): only a build a month newer is worth
/// the ~200 MB download. ytd's macOS ffmpeg is tagged `<version>-<build>`
/// (`9.1-2`): only a higher one counts, so it never downgrades.
const FFMPEG_REFRESH_DAYS: i64 = 30;

fn is_stale(tool: Tool, installed: &str, latest: &str) -> bool {
    if installed == latest {
        return false;
    }
    if tool != Tool::Ffmpeg {
        return true;
    }
    let date = |raw: &str| chrono::NaiveDate::parse_from_str(raw, "%Y-%m-%d").ok();
    if let (Some(installed), Some(latest)) = (date(installed), date(latest)) {
        return (latest - installed).num_days() >= FFMPEG_REFRESH_DAYS;
    }
    match (build_tag(installed), build_tag(latest)) {
        (Some(installed), Some(latest)) => latest > installed,
        _ => true,
    }
}

/// `9.1-2` -> ([9, 1], 2): ffmpeg's version numbers, then the build.
fn build_tag(raw: &str) -> Option<(Vec<u32>, u32)> {
    let (version, build) = raw.rsplit_once('-')?;
    let version = version
        .split('.')
        .map(|part| part.parse().ok())
        .collect::<Option<Vec<u32>>>()?;
    Some((version, build.parse().ok()?))
}

impl Release {
    pub(crate) fn asset_url(&self, name: &str) -> Option<&str> {
        self.assets
            .iter()
            .find(|asset| asset.name == name)
            .map(|asset| asset.browser_download_url.as_str())
    }

    /// A plan's rolling tag is republished in place, so its version is the
    /// publish date; any other release is its tag.
    fn version_for(&self, plan: &Plan) -> String {
        if plan.tag.is_some() {
            if let Some(date) = self.published_at.as_deref().and_then(|d| d.get(..10)) {
                return date.to_string();
            }
        }
        self.tag_name.clone()
    }
}

/// rustls only, bounded timeouts, and no redirect from https to http.
pub fn http_client() -> Result<reqwest::Client> {
    let policy = reqwest::redirect::Policy::custom(|attempt| {
        if attempt.previous().len() >= 10 {
            return attempt.error("too many redirects");
        }
        let downgrade = attempt
            .previous()
            .last()
            .is_some_and(|prev| prev.scheme() == "https")
            && attempt.url().scheme() == "http";
        if downgrade {
            attempt.error("refusing https to http redirect")
        } else {
            attempt.follow()
        }
    });
    reqwest::Client::builder()
        .use_rustls_tls()
        .user_agent(format!("ytd/{}", crate::VERSION))
        .connect_timeout(Duration::from_secs(20))
        .read_timeout(Duration::from_secs(60))
        .redirect(policy)
        .build()
        .context("failed to build HTTP client")
}

/// Install (or update) one tool. Returns the release version installed.
pub async fn install(tool: Tool, progress: &ProgressHandle) -> Result<String> {
    let Some(plan) = plan(tool) else {
        bail!("{} cannot be auto-installed on this platform", tool.key());
    };
    let client = http_client()?;
    let version = install_with(
        &client,
        &Github::default(),
        &plan,
        &config::tools_dir(),
        progress,
    )
    .await
    .with_context(|| {
        if tool == Tool::Ffmpeg && cfg!(target_os = "macos") {
            MACOS_FFMPEG_HINT.to_string()
        } else {
            format!("installing {}", tool.key())
        }
    })?;
    let installed_at = chrono::Local::now().format("%Y-%m-%d").to_string();
    let recorded = version.clone();
    config::edit_config(move |config| {
        config.tools.insert(
            tool.key().to_string(),
            ToolRecord {
                version: recorded,
                installed_at,
            },
        );
    })?;
    Ok(version)
}

/// Install every missing tool, in order. A tool that fails to install does
/// not stop the others, and any failure is returned as the error even when
/// a fallback (an ffmpeg on PATH) would let [`resolve`] succeed: callers say
/// so and then use [`resolve`].
pub async fn install_missing(progress_for: impl Fn(Tool) -> ProgressHandle) -> Result<ToolPaths> {
    let mut errors = Vec::new();
    for tool in missing() {
        let progress = progress_for(tool);
        match install(tool, &progress).await {
            Ok(_) => progress.finish(),
            Err(error) => {
                progress.abandon();
                errors.push(format!("{error:#}"));
            }
        }
    }
    if !errors.is_empty() {
        bail!("{}", errors.join("; "));
    }
    resolve()
}

/// The tools [`update_all`] touches: ours, missing or wanted as our own
/// ([`wants_own`]), and installable here.
pub fn managed() -> Vec<Tool> {
    Tool::ALL
        .into_iter()
        .filter(|tool| {
            let ours = config::tools_dir().join(tool.exe_name()).is_file();
            (ours || wants_own(*tool) || locate(*tool).is_none()) && can_install(*tool)
        })
        .collect()
}

/// Re-install every tool ytd manages (those in our `tools/` folder, any that
/// are missing, and ffmpeg), whatever their version: `ytd tools update
/// --force`. A yt-dlp or deno found on PATH is the user's to update.
pub async fn update_all(progress_for: impl Fn(Tool) -> ProgressHandle) -> Result<ToolPaths> {
    update_tools(&managed(), progress_for).await
}

/// Re-install exactly these tools (auto-update passes only the stale ones).
pub async fn update_tools(
    wanted: &[Tool],
    progress_for: impl Fn(Tool) -> ProgressHandle,
) -> Result<ToolPaths> {
    let mut errors = Vec::new();
    for &tool in wanted {
        let progress = progress_for(tool);
        match install(tool, &progress).await {
            Ok(_) => progress.finish(),
            Err(error) => {
                progress.abandon();
                errors.push(format!("{error:#}"));
            }
        }
    }
    if !errors.is_empty() {
        bail!("{}", errors.join("; "));
    }
    resolve()
}

pub(crate) fn pinned(github: &Github, repo: &str, url: &str) -> Result<()> {
    let prefix = format!("{}/{}/releases/download/", github.web, repo);
    if !url.starts_with(&prefix) {
        bail!("refusing download from unexpected host: {url}");
    }
    Ok(())
}

/// A release whose assets did not fit together: one is missing, or the
/// download does not match its checksum. A rolling tag re-uploads its
/// assets one after another (about 20 s apart), so this can be a release
/// caught mid-refresh.
#[derive(Debug)]
struct Republishing(String);

impl std::fmt::Display for Republishing {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Republishing {}

/// How long to wait before reading a rolling release again.
#[cfg(not(test))]
const REPUBLISH_WAIT: Duration = Duration::from_secs(30);
#[cfg(test)]
const REPUBLISH_WAIT: Duration = Duration::from_millis(20);

/// Install a plan. A plan with a rolling tag whose release was caught
/// mid-refresh is read and installed once more after [`REPUBLISH_WAIT`].
async fn install_with(
    client: &reqwest::Client,
    github: &Github,
    plan: &Plan,
    dir: &Path,
    progress: &ProgressHandle,
) -> Result<String> {
    match install_once(client, github, plan, dir, progress).await {
        Err(error) if plan.tag.is_some() && error.is::<Republishing>() => {
            // Not "verifying" or the failed try's full bar while waiting.
            progress.restart_bar();
            tokio::time::sleep(REPUBLISH_WAIT).await;
            install_once(client, github, plan, dir, progress).await
        }
        result => result,
    }
}

async fn install_once(
    client: &reqwest::Client,
    github: &Github,
    plan: &Plan,
    dir: &Path,
    progress: &ProgressHandle,
) -> Result<String> {
    progress.set_status(DOWNLOADING);
    let release = plan_release(client, github, plan).await?;
    let missing = |name: &str| Republishing(format!("release {} has no {name}", release.tag_name));
    let asset_url = release
        .asset_url(&plan.asset)
        .ok_or_else(|| missing(&plan.asset))?
        .to_string();
    pinned(github, plan.repo, &asset_url)?;
    let sums_name = match &plan.sums {
        Sums::Combined(name) => name.to_string(),
        Sums::Sidecar => format!("{}.sha256sum", plan.asset),
    };
    let sums_url = release
        .asset_url(&sums_name)
        .ok_or_else(|| missing(&sums_name))?
        .to_string();
    pinned(github, plan.repo, &sums_url)?;
    let sums = fetch_text(client, &sums_url, MB).await?;
    let expected = parse_sums(&sums, &plan.asset)
        .ok_or_else(|| Republishing(format!("no checksum for {} in {sums_name}", plan.asset)))?;

    tokio::fs::create_dir_all(dir)
        .await
        .with_context(|| format!("failed to create {}", dir.display()))?;
    let download = dir.join(format!(".download-{}", plan.asset));
    let result = async {
        download_to(client, &asset_url, &download, plan.max_bytes, progress).await?;
        progress.set_status(VERIFYING);
        let actual = sha256_file(&download).await?;
        if !actual.eq_ignore_ascii_case(&expected) {
            return Err(Republishing(format!("checksum mismatch for {}", plan.asset)).into());
        }
        progress.set_status(EXTRACTING);
        let plan = plan.clone();
        let dir = dir.to_path_buf();
        let download = download.clone();
        tokio::task::spawn_blocking(move || place(&plan, &download, &dir))
            .await
            .context("extract task failed")??;
        anyhow::Ok(())
    }
    .await;
    let _ = tokio::fs::remove_file(&download).await;
    result?;
    Ok(release.version_for(plan))
}

pub(crate) async fn fetch_text(client: &reqwest::Client, url: &str, max: u64) -> Result<String> {
    let response = client
        .get(url)
        .send()
        .await
        .and_then(reqwest::Response::error_for_status)
        .with_context(|| format!("failed to download {url}"))?;
    let bytes = response.bytes().await.context("failed to read checksums")?;
    if bytes.len() as u64 > max {
        bail!("checksum file too large");
    }
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

/// Stream `url` into `dest` with a size cap, retrying transient failures.
pub(crate) async fn download_to(
    client: &reqwest::Client,
    url: &str,
    dest: &Path,
    max: u64,
    progress: &ProgressHandle,
) -> Result<()> {
    let mut attempt = 0;
    loop {
        attempt += 1;
        match download_once(client, url, dest, max, progress).await {
            Ok(()) => return Ok(()),
            Err(error) if attempt < 4 && is_transient(&error) => {
                progress.restart_bar();
                tokio::time::sleep(Duration::from_millis(400 * (1 << attempt))).await;
            }
            Err(error) => return Err(error),
        }
    }
}

fn is_transient(error: &anyhow::Error) -> bool {
    error.chain().any(|cause| {
        cause.downcast_ref::<reqwest::Error>().is_some_and(|e| {
            e.is_timeout()
                || e.is_connect()
                || e.status()
                    .is_some_and(|s| matches!(s.as_u16(), 429 | 502 | 503 | 504))
        })
    })
}

async fn download_once(
    client: &reqwest::Client,
    url: &str,
    dest: &Path,
    max: u64,
    progress: &ProgressHandle,
) -> Result<()> {
    let response = client
        .get(url)
        .send()
        .await
        .and_then(reqwest::Response::error_for_status)
        .with_context(|| format!("failed to download {url}"))?;
    let total = response.content_length().unwrap_or(0);
    if total > max {
        bail!("download is larger than the {} MB cap", max / MB);
    }
    // Bytes are coming: a caller still showing "starting" (the app update)
    // would keep a sliding bar beside a growing size.
    progress.set_status(DOWNLOADING);
    progress.set_length(total);
    progress.set_position(0);
    let mut file = tokio::fs::File::create(dest)
        .await
        .with_context(|| format!("failed to create {}", dest.display()))?;
    let mut stream = response.bytes_stream();
    let mut written: u64 = 0;
    while let Some(chunk) = stream.next().await {
        progress.check_control()?;
        let chunk = chunk.context("download interrupted")?;
        written += chunk.len() as u64;
        if written > max {
            bail!("download is larger than the {} MB cap", max / MB);
        }
        file.write_all(&chunk)
            .await
            .with_context(|| format!("failed to write {}", dest.display()))?;
        progress.set_position(written);
    }
    file.flush().await?;
    file.sync_all().await?;
    Ok(())
}

pub(crate) async fn sha256_file(path: &Path) -> Result<String> {
    let path = path.to_path_buf();
    tokio::task::spawn_blocking(move || -> Result<String> {
        use std::io::Read;
        let mut file = std::fs::File::open(&path)?;
        let mut hasher = Sha256::new();
        let mut buffer = vec![0_u8; 64 * 1024];
        loop {
            let read = file.read(&mut buffer)?;
            if read == 0 {
                break;
            }
            hasher.update(&buffer[..read]);
        }
        Ok(format!("{:x}", hasher.finalize()))
    })
    .await
    .context("hash task failed")?
}

fn is_sha256(token: &str) -> bool {
    token.len() == 64 && token.bytes().all(|b| b.is_ascii_hexdigit())
}

/// The SHA-256 for `name` in a checksum file. Accepts GNU `hash  name` /
/// `hash *name` lines, and a file holding one bare hash (deno's Windows
/// sidecars are PowerShell `Get-FileHash` output).
pub(crate) fn parse_sums(text: &str, name: &str) -> Option<String> {
    for line in text.lines() {
        let mut tokens = line.split_whitespace();
        let (Some(hash), Some(file)) = (tokens.next(), tokens.next()) else {
            continue;
        };
        let file = file.trim_start_matches('*');
        let file = file.rsplit(['/', '\\']).next().unwrap_or(file);
        if is_sha256(hash) && file == name {
            return Some(hash.to_ascii_lowercase());
        }
    }
    let hashes: Vec<&str> = text
        .split(|ch: char| !ch.is_ascii_hexdigit())
        .filter(|token| is_sha256(token))
        .collect();
    match hashes.as_slice() {
        [only] => Some(only.to_ascii_lowercase()),
        _ => None,
    }
}

/// Move the verified download into `dir`: as-is, or the wanted members of
/// its archive. Each file lands via `<name>.tmp` + rename.
fn place(plan: &Plan, download: &Path, dir: &Path) -> Result<()> {
    match plan.archive {
        Archive::Raw => {
            let target = dir.join(&plan.members[0]);
            replace(download, &target, true)?;
        }
        Archive::Zip => {
            let file = std::fs::File::open(download)?;
            let mut archive = zip::ZipArchive::new(file).context("not a zip archive")?;
            let mut found = Vec::new();
            for index in 0..archive.len() {
                let mut entry = archive.by_index(index)?;
                if !entry.is_file() {
                    continue;
                }
                let Some(name) = entry
                    .enclosed_name()
                    .and_then(|path| path.file_name().map(|n| n.to_string_lossy().into_owned()))
                else {
                    continue;
                };
                if plan.members.contains(&name) && !found.contains(&name) {
                    let tmp = dir.join(format!("{name}.tmp"));
                    let mut out = std::fs::File::create(&tmp)?;
                    std::io::copy(&mut entry, &mut out)?;
                    out.sync_all()?;
                    drop(out);
                    replace(&tmp, &dir.join(&name), false)?;
                    found.push(name);
                }
            }
            ensure_all_found(plan, &found)?;
        }
        Archive::TarXz => {
            let tar_path = dir.join(".extract.tar");
            let result = (|| -> Result<()> {
                {
                    let mut input = std::io::BufReader::new(std::fs::File::open(download)?);
                    let mut output = std::io::BufWriter::new(std::fs::File::create(&tar_path)?);
                    lzma_rs::xz_decompress(&mut input, &mut output)
                        .map_err(|e| anyhow::anyhow!("bad xz archive: {e:?}"))?;
                }
                let mut archive = tar::Archive::new(std::fs::File::open(&tar_path)?);
                let mut found = Vec::new();
                for entry in archive.entries()? {
                    let mut entry = entry?;
                    if !entry.header().entry_type().is_file() {
                        continue;
                    }
                    let Some(name) = entry
                        .path()?
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                    else {
                        continue;
                    };
                    if plan.members.contains(&name) && !found.contains(&name) {
                        let tmp = dir.join(format!("{name}.tmp"));
                        let mut out = std::fs::File::create(&tmp)?;
                        std::io::copy(&mut entry, &mut out)?;
                        out.sync_all()?;
                        drop(out);
                        replace(&tmp, &dir.join(&name), false)?;
                        found.push(name);
                    }
                }
                ensure_all_found(plan, &found)
            })();
            let _ = std::fs::remove_file(&tar_path);
            result?;
        }
    }
    Ok(())
}

fn ensure_all_found(plan: &Plan, found: &[String]) -> Result<()> {
    let absent: Vec<&String> = plan
        .members
        .iter()
        .filter(|member| !found.contains(member))
        .collect();
    if !absent.is_empty() {
        bail!(
            "{} is missing {}",
            plan.asset,
            absent
                .iter()
                .map(|s| s.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        );
    }
    Ok(())
}

fn replace(from: &Path, to: &Path, copy: bool) -> Result<()> {
    if copy {
        let tmp = to.with_extension("tmp");
        std::fs::copy(from, &tmp).with_context(|| format!("failed to write {}", tmp.display()))?;
        std::fs::rename(&tmp, to)
            .with_context(|| format!("failed to replace {} (is it running?)", to.display()))?;
    } else {
        std::fs::rename(from, to)
            .with_context(|| format!("failed to replace {} (is it running?)", to.display()))?;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(to, std::fs::Permissions::from_mode(0o755))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::io::Write;
    use std::sync::atomic::Ordering;
    use std::sync::Arc;

    use crate::progress::JobSnapshot;

    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    use super::*;

    #[test]
    fn plans_cover_desktop_targets() {
        assert_eq!(
            plan_for(Tool::YtDlp, "windows", "x86_64").unwrap().asset,
            "yt-dlp.exe"
        );
        assert_eq!(
            plan_for(Tool::YtDlp, "macos", "aarch64").unwrap().asset,
            "yt-dlp_macos"
        );
        assert_eq!(
            plan_for(Tool::Ffmpeg, "linux", "x86_64").unwrap().archive,
            Archive::TarXz
        );
        for (os, arch) in [
            ("windows", "x86_64"),
            ("windows", "aarch64"),
            ("linux", "x86_64"),
            ("linux", "aarch64"),
        ] {
            let plan = plan_for(Tool::Ffmpeg, os, arch).unwrap();
            assert_eq!(plan.release_path(), "tags/latest", "{os} {arch}");
        }
        assert_eq!(
            plan_for(Tool::Ffmpeg, "macos", "aarch64")
                .unwrap()
                .release_path(),
            "latest"
        );
        assert_eq!(
            plan_for(Tool::YtDlp, "windows", "x86_64")
                .unwrap()
                .release_path(),
            "latest"
        );
        for (arch, asset) in [
            ("aarch64", "ffmpeg-aarch64-apple-darwin.zip"),
            ("x86_64", "ffmpeg-x86_64-apple-darwin.zip"),
        ] {
            let mac = plan_for(Tool::Ffmpeg, "macos", arch).unwrap();
            assert_eq!(mac.repo, "danted4/ffmpeg-macos");
            assert_eq!(mac.asset, asset);
            assert_eq!(mac.archive, Archive::Zip);
            assert!(matches!(mac.sums, Sums::Combined("SHA256SUMS")));
            assert_eq!(mac.members, ["ffmpeg", "ffprobe"]);
        }
        let deno = plan_for(Tool::Deno, "windows", "x86_64").unwrap();
        assert_eq!(deno.asset, "deno-x86_64-pc-windows-msvc.zip");
        assert_eq!(deno.members, vec!["deno.exe".to_string()]);
    }

    #[test]
    fn ffmpeg_is_stale_only_after_a_month() {
        assert!(
            !is_stale(Tool::Ffmpeg, "2026-11-24", "2026-11-25"),
            "daily rebuild"
        );
        assert!(!is_stale(Tool::Ffmpeg, "2026-11-01", "2026-11-30"));
        assert!(is_stale(Tool::Ffmpeg, "2026-10-01", "2026-11-25"));
        assert!(is_stale(Tool::Ffmpeg, "junk", "2026-11-25"));
        assert!(is_stale(Tool::YtDlp, "2026.11.23", "2026.11.25"));
        assert!(!is_stale(Tool::YtDlp, "2026.11.23", "2026.11.23"));
    }

    #[test]
    fn parses_gnu_and_powershell_sums() {
        let hash = "a".repeat(64);
        let other = "b".repeat(64);
        let gnu = format!("{other}  yt-dlp\n{hash}  yt-dlp.exe\n");
        assert_eq!(parse_sums(&gnu, "yt-dlp.exe"), Some(hash.clone()));
        assert_eq!(parse_sums(&gnu, "yt-dlp"), Some(other.clone()));
        let star = format!("{hash} *file.zip");
        assert_eq!(parse_sums(&star, "file.zip"), Some(hash.clone()));
        let ps = format!(
            "Algorithm : SHA256\nHash      : {}\nPath      : C:\\a\\deno.zip\n",
            hash.to_uppercase()
        );
        assert_eq!(
            parse_sums(&ps, "deno-x86_64-pc-windows-msvc.zip"),
            Some(hash)
        );
        assert_eq!(parse_sums(&gnu, "missing.zip"), None);
    }

    #[test]
    fn pin_rejects_other_hosts() {
        let github = Github::default();
        assert!(pinned(
            &github,
            "yt-dlp/yt-dlp",
            "https://github.com/yt-dlp/yt-dlp/releases/download/1/yt-dlp.exe"
        )
        .is_ok());
        assert!(pinned(&github, "yt-dlp/yt-dlp", "https://evil.example/yt-dlp.exe").is_err());
        assert!(pinned(
            &github,
            "yt-dlp/yt-dlp",
            "https://github.com/other/repo/releases/download/1/x"
        )
        .is_err());
    }

    /// FFmpeg-Builds' newest release is a dated `autobuild-*` for an hour
    /// or more each day, without the `master-latest` names: a plan with a
    /// tag installs from that tag instead.
    #[tokio::test]
    async fn a_tagged_plan_ignores_a_newer_dated_release() {
        let bytes = b"ffmpeg-bytes".to_vec();
        let mut routes = HashMap::new();
        routes.insert(
            "/o/ff/releases/download/latest/ffmpeg".to_string(),
            bytes.clone(),
        );
        routes.insert(
            "/o/ff/releases/download/latest/ffmpeg.sha256sum".to_string(),
            format!("{}  ffmpeg", sha_hex(&bytes)).into_bytes(),
        );
        let (listener, base) = bind().await;
        routes.insert(
            "/repos/o/ff/releases/latest".to_string(),
            release_json(
                &base,
                "o/ff",
                "autobuild-2026-12-02-15-56",
                &["ffmpeg-N-1-win64-gpl.zip"],
            ),
        );
        routes.insert(
            "/repos/o/ff/releases/tags/latest".to_string(),
            release_json(&base, "o/ff", "latest", &["ffmpeg", "ffmpeg.sha256sum"]),
        );
        serve(listener, once(routes));
        let github = Github {
            api: base.clone(),
            web: base,
        };
        let plan = Plan {
            repo: "o/ff",
            tag: Some("latest"),
            asset: "ffmpeg".into(),
            sums: Sums::Sidecar,
            archive: Archive::Raw,
            members: vec!["ffmpeg".into()],
            max_bytes: MB,
        };
        let dir = tempfile::tempdir().unwrap();
        let version = install_with(
            &http_client().unwrap(),
            &github,
            &plan,
            dir.path(),
            &ProgressHandle::Hidden,
        )
        .await
        .unwrap();
        assert_eq!(version, "2026-11-24", "the rolling tag's publish date");
        assert_eq!(std::fs::read(dir.path().join("ffmpeg")).unwrap(), bytes);
    }

    /// A rolling release caught mid-refresh: its new checksums are up while
    /// the archive is still the old one. The install reads it again.
    async fn mid_refresh(tag: Option<&'static str>) -> Result<String> {
        let old = b"old-ffmpeg".to_vec();
        let new = b"new-ffmpeg".to_vec();
        let new_sums = format!("{}  ffmpeg", sha_hex(&new)).into_bytes();
        let (listener, base) = bind().await;
        let release_path = if tag.is_some() {
            "tags/latest"
        } else {
            "latest"
        };
        let mut routes = HashMap::new();
        routes.insert(
            format!("/repos/o/ff/releases/{release_path}"),
            vec![release_json(&base, "o/ff", "latest", &["ffmpeg", "SUMS"])],
        );
        routes.insert(
            "/o/ff/releases/download/latest/ffmpeg".to_string(),
            vec![old, new],
        );
        routes.insert(
            "/o/ff/releases/download/latest/SUMS".to_string(),
            vec![new_sums],
        );
        serve(listener, routes);
        let github = Github {
            api: base.clone(),
            web: base,
        };
        let plan = Plan {
            repo: "o/ff",
            tag,
            asset: "ffmpeg".into(),
            sums: Sums::Combined("SUMS"),
            archive: Archive::Raw,
            members: vec!["ffmpeg".into()],
            max_bytes: MB,
        };
        let dir = tempfile::tempdir().unwrap();
        let result = install_with(
            &http_client().unwrap(),
            &github,
            &plan,
            dir.path(),
            &ProgressHandle::Hidden,
        )
        .await;
        if result.is_ok() {
            assert_eq!(
                std::fs::read(dir.path().join("ffmpeg")).unwrap(),
                b"new-ffmpeg"
            );
        }
        result
    }

    #[tokio::test]
    async fn a_rolling_release_caught_mid_refresh_is_read_again() {
        assert_eq!(mid_refresh(Some("latest")).await.unwrap(), "2026-11-24");
    }

    #[tokio::test]
    async fn only_a_rolling_release_is_read_again() {
        let error = mid_refresh(None).await.unwrap_err();
        assert!(
            format!("{error:#}").contains("checksum mismatch"),
            "{error:#}"
        );
    }

    /// The app update's toast starts at "starting"; once the download
    /// answers it must say "downloading", so its bar shows the fraction.
    #[tokio::test]
    async fn a_download_reports_downloading() {
        let body = vec![7_u8; 4096];
        let (listener, base) = bind().await;
        serve(
            listener,
            once(HashMap::from([("/o/app/bin".to_string(), body.clone())])),
        );
        let snapshot = Arc::new(JobSnapshot::default());
        snapshot.set_status(crate::progress::STARTING);
        let dir = tempfile::tempdir().unwrap();
        download_to(
            &http_client().unwrap(),
            &format!("{base}/o/app/bin"),
            &dir.path().join("bin"),
            MB,
            &ProgressHandle::gui(Arc::clone(&snapshot)),
        )
        .await
        .unwrap();
        assert_eq!(snapshot.status(), DOWNLOADING);
        assert_eq!(snapshot.total.load(Ordering::Relaxed), body.len() as u64);
        assert_eq!(
            snapshot.downloaded.load(Ordering::Relaxed),
            body.len() as u64
        );
    }

    fn sha_hex(bytes: &[u8]) -> String {
        format!("{:x}", Sha256::digest(bytes))
    }

    fn release_json(base: &str, repo: &str, tag: &str, assets: &[&str]) -> Vec<u8> {
        let assets: Vec<serde_json::Value> = assets
            .iter()
            .map(|name| {
                serde_json::json!({
                    "name": name,
                    "browser_download_url": format!("{base}/{repo}/releases/download/{tag}/{name}"),
                })
            })
            .collect();
        serde_json::to_vec(&serde_json::json!({
            "tag_name": tag,
            "published_at": "2026-11-24T10:00:00Z",
            "assets": assets,
        }))
        .unwrap()
    }

    fn raw_plan() -> Plan {
        Plan {
            repo: "o/tool",
            tag: None,
            asset: "tool-bin".into(),
            sums: Sums::Combined("SUMS"),
            archive: Archive::Raw,
            members: vec!["tool".into()],
            max_bytes: MB,
        }
    }

    #[tokio::test]
    async fn installs_a_raw_binary_after_checking_its_hash() {
        let body = b"#!/bin/sh\necho hi\n".to_vec();
        let sums = format!("{}  tool-bin\n", sha_hex(&body));
        let mut routes = HashMap::new();
        routes.insert(
            "/o/tool/releases/download/v1/tool-bin".to_string(),
            body.clone(),
        );
        routes.insert(
            "/o/tool/releases/download/v1/SUMS".to_string(),
            sums.into_bytes(),
        );
        let base =
            serve_with_release(routes, "o/tool", "latest", "v1", &["tool-bin", "SUMS"]).await;
        let github = Github {
            api: base.clone(),
            web: base.clone(),
        };
        let dir = tempfile::tempdir().unwrap();
        let client = http_client().unwrap();
        let version = install_with(
            &client,
            &github,
            &raw_plan(),
            dir.path(),
            &ProgressHandle::Hidden,
        )
        .await
        .unwrap();
        assert_eq!(version, "v1");
        assert_eq!(std::fs::read(dir.path().join("tool")).unwrap(), body);
        assert!(!dir.path().join(".download-tool-bin").exists());
    }

    #[tokio::test]
    async fn refuses_a_binary_whose_hash_differs() {
        let mut routes = HashMap::new();
        routes.insert(
            "/o/tool/releases/download/v1/tool-bin".to_string(),
            b"tampered".to_vec(),
        );
        routes.insert(
            "/o/tool/releases/download/v1/SUMS".to_string(),
            format!("{}  tool-bin\n", sha_hex(b"original")).into_bytes(),
        );
        let base =
            serve_with_release(routes, "o/tool", "latest", "v1", &["tool-bin", "SUMS"]).await;
        let github = Github {
            api: base.clone(),
            web: base,
        };
        let dir = tempfile::tempdir().unwrap();
        let error = install_with(
            &http_client().unwrap(),
            &github,
            &raw_plan(),
            dir.path(),
            &ProgressHandle::Hidden,
        )
        .await
        .unwrap_err();
        assert!(format!("{error:#}").contains("checksum mismatch"));
        assert!(!dir.path().join("tool").exists());
    }

    #[test]
    fn macos_ffmpeg_tags_only_move_up() {
        assert!(!is_stale(Tool::Ffmpeg, "9.1-1", "9.1-1"));
        assert!(is_stale(Tool::Ffmpeg, "9.1-1", "9.1-2"), "library bump");
        assert!(is_stale(Tool::Ffmpeg, "9.1-2", "9.2-1"), "new ffmpeg");
        assert!(
            is_stale(Tool::Ffmpeg, "9.1-9", "9.10-1"),
            "numeric, not text"
        );
        assert!(
            !is_stale(Tool::Ffmpeg, "9.1-2", "9.1-1"),
            "never downgrades"
        );
        assert!(
            !is_stale(Tool::Ffmpeg, "9.2-1", "9.1-5"),
            "never downgrades"
        );
    }

    /// The macOS plan as published by danted4/ffmpeg-macos: a zip holding
    /// ffmpeg and ffprobe at its root, and one SHA256SUMS for the release.
    #[tokio::test]
    async fn installs_macos_ffmpeg_from_combined_sums() {
        let mut zip_bytes = Vec::new();
        {
            let mut writer = zip::ZipWriter::new(std::io::Cursor::new(&mut zip_bytes));
            let options = zip::write::SimpleFileOptions::default();
            writer.start_file("ffmpeg", options).unwrap();
            writer.write_all(b"ffmpeg-mac").unwrap();
            writer.start_file("ffprobe", options).unwrap();
            writer.write_all(b"ffprobe-mac").unwrap();
            writer.finish().unwrap();
        }
        let plan = plan_for(Tool::Ffmpeg, "macos", "aarch64").unwrap();
        let repo = plan.repo;
        let mut routes = HashMap::new();
        routes.insert(
            format!("/{repo}/releases/download/9.1-1/{}", plan.asset),
            zip_bytes.clone(),
        );
        routes.insert(
            format!("/{repo}/releases/download/9.1-1/SHA256SUMS"),
            format!(
                "{}  ffmpeg-x86_64-apple-darwin.zip\n{}  {}\n",
                sha_hex(b"other"),
                sha_hex(&zip_bytes),
                plan.asset
            )
            .into_bytes(),
        );
        let base = serve_with_release(
            routes,
            repo,
            "latest",
            "9.1-1",
            &[plan.asset.as_str(), "SHA256SUMS"],
        )
        .await;
        let github = Github {
            api: base.clone(),
            web: base,
        };
        let dir = tempfile::tempdir().unwrap();
        let version = install_with(
            &http_client().unwrap(),
            &github,
            &plan,
            dir.path(),
            &ProgressHandle::Hidden,
        )
        .await
        .unwrap();
        assert_eq!(version, "9.1-1");
        assert_eq!(
            std::fs::read(dir.path().join("ffmpeg")).unwrap(),
            b"ffmpeg-mac"
        );
        assert_eq!(
            std::fs::read(dir.path().join("ffprobe")).unwrap(),
            b"ffprobe-mac"
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(dir.path().join("ffmpeg"))
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o755, 0o755, "executable");
        }
    }

    #[tokio::test]
    async fn extracts_members_from_a_zip() {
        let mut zip_bytes = Vec::new();
        {
            let mut writer = zip::ZipWriter::new(std::io::Cursor::new(&mut zip_bytes));
            let options = zip::write::SimpleFileOptions::default();
            writer.start_file("pkg/bin/ffmpeg", options).unwrap();
            writer.write_all(b"ffmpeg-bytes").unwrap();
            writer.start_file("pkg/bin/ffprobe", options).unwrap();
            writer.write_all(b"ffprobe-bytes").unwrap();
            writer.start_file("pkg/doc/readme.txt", options).unwrap();
            writer.write_all(b"ignored").unwrap();
            writer.finish().unwrap();
        }
        let mut routes = HashMap::new();
        routes.insert(
            "/o/ff/releases/download/latest/ff.zip".to_string(),
            zip_bytes.clone(),
        );
        routes.insert(
            "/o/ff/releases/download/latest/ff.zip.sha256sum".to_string(),
            format!("{}  ff.zip", sha_hex(&zip_bytes)).into_bytes(),
        );
        let base = serve_with_release(
            routes,
            "o/ff",
            "tags/latest",
            "latest",
            &["ff.zip", "ff.zip.sha256sum"],
        )
        .await;
        let github = Github {
            api: base.clone(),
            web: base,
        };
        let plan = Plan {
            repo: "o/ff",
            tag: Some("latest"),
            asset: "ff.zip".into(),
            sums: Sums::Sidecar,
            archive: Archive::Zip,
            members: vec!["ffmpeg".into(), "ffprobe".into()],
            max_bytes: MB,
        };
        let dir = tempfile::tempdir().unwrap();
        let version = install_with(
            &http_client().unwrap(),
            &github,
            &plan,
            dir.path(),
            &ProgressHandle::Hidden,
        )
        .await
        .unwrap();
        assert_eq!(version, "2026-11-24", "rolling tag uses the publish date");
        assert_eq!(
            std::fs::read(dir.path().join("ffmpeg")).unwrap(),
            b"ffmpeg-bytes"
        );
        assert_eq!(
            std::fs::read(dir.path().join("ffprobe")).unwrap(),
            b"ffprobe-bytes"
        );
        assert!(!dir.path().join("readme.txt").exists());
    }

    /// ffmpeg is missing until ytd's own folder has it, even with one on
    /// PATH (that one stays the fallback for `locate`).
    #[test]
    fn ffmpeg_on_path_still_counts_as_missing() {
        let _env = crate::config::test_env::temp_config();
        assert!(wants_own(Tool::Ffmpeg));
        assert!(!wants_own(Tool::YtDlp));
        assert!(missing().contains(&Tool::Ffmpeg));
        assert!(managed().contains(&Tool::Ffmpeg));
        let dir = config::tools_dir();
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(Tool::Ffmpeg.exe_name()), b"bin").unwrap();
        assert!(!missing().contains(&Tool::Ffmpeg));
        assert_eq!(
            locate(Tool::Ffmpeg),
            Some(dir.join(Tool::Ffmpeg.exe_name()))
        );
    }

    /// "update tools" asks GitHub first: a tool at the latest release is
    /// skipped; one behind it, or with no recorded version, is installed.
    #[tokio::test]
    async fn update_tools_skips_tools_at_the_latest_release() {
        let _env = crate::config::test_env::temp_config();
        // All three in ytd's own folder, so PATH on the test machine does
        // not matter.
        let dir = config::tools_dir();
        std::fs::create_dir_all(&dir).unwrap();
        for tool in Tool::ALL {
            std::fs::write(dir.join(tool.exe_name()), b"bin").unwrap();
        }
        let record = |version: &str| ToolRecord {
            version: version.into(),
            installed_at: "2026-11-27".into(),
        };
        config::edit_config(|cfg| {
            cfg.tools.insert(Tool::YtDlp.key().into(), record("v2"));
            cfg.tools.insert(Tool::Ffmpeg.key().into(), record("v1"));
        })
        .unwrap();

        let (listener, base) = bind().await;
        let routes = Tool::ALL
            .into_iter()
            .map(|tool| {
                let plan = plan(tool).unwrap();
                (
                    format!("/repos/{}/releases/{}", plan.repo, plan.release_path()),
                    release_json(&base, plan.repo, "v2", &[]),
                )
            })
            .collect();
        serve(listener, once(routes));
        let github = Github {
            api: base.clone(),
            web: base,
        };

        let wanted = needing_update_with(&http_client().unwrap(), &github)
            .await
            .unwrap();
        // yt-dlp is at v2; ffmpeg is behind; deno has no recorded version.
        assert_eq!(wanted, vec![Tool::Ffmpeg, Tool::Deno]);
    }

    /// A missing ffprobe re-installs ffmpeg even at the latest release, and
    /// a failed release lookup (yt-dlp: 404) lists that tool instead of
    /// cancelling the others.
    #[tokio::test]
    async fn update_tools_repairs_missing_files_and_survives_a_failed_lookup() {
        let _env = crate::config::test_env::temp_config();
        let dir = config::tools_dir();
        std::fs::create_dir_all(&dir).unwrap();
        for tool in Tool::ALL {
            for member in plan(tool).unwrap().members {
                std::fs::write(dir.join(member), b"bin").unwrap();
            }
        }
        std::fs::remove_file(dir.join(exe_for(std::env::consts::OS, "ffprobe"))).unwrap();
        config::edit_config(|cfg| {
            for tool in Tool::ALL {
                cfg.tools.insert(
                    tool.key().into(),
                    ToolRecord {
                        version: "v2".into(),
                        installed_at: "2026-11-27".into(),
                    },
                );
            }
        })
        .unwrap();

        let (listener, base) = bind().await;
        // No route for yt-dlp's repo: its lookup gets a 404.
        let routes = [Tool::Ffmpeg, Tool::Deno]
            .into_iter()
            .map(|tool| {
                let plan = plan(tool).unwrap();
                (
                    format!("/repos/{}/releases/{}", plan.repo, plan.release_path()),
                    release_json(&base, plan.repo, "v2", &[]),
                )
            })
            .collect();
        serve(listener, once(routes));
        let github = Github {
            api: base.clone(),
            web: base,
        };

        let wanted = needing_update_with(&http_client().unwrap(), &github)
            .await
            .unwrap();
        assert_eq!(wanted, vec![Tool::YtDlp, Tool::Ffmpeg]);
    }

    /// Start a server whose `/repos/<repo>/releases/<release_path>` names
    /// its own URLs.
    async fn serve_with_release(
        mut routes: HashMap<String, Vec<u8>>,
        repo: &str,
        release_path: &str,
        tag: &str,
        assets: &[&str],
    ) -> String {
        let (listener, base) = bind().await;
        routes.insert(
            format!("/repos/{repo}/releases/{release_path}"),
            release_json(&base, repo, tag, assets),
        );
        serve(listener, once(routes));
        base
    }

    /// A listener on a free port, bound once so no parallel test takes it.
    async fn bind() -> (tokio::net::TcpListener, String) {
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        (listener, base)
    }

    /// Each path answers with one body.
    fn once(routes: HashMap<String, Vec<u8>>) -> HashMap<String, Vec<Vec<u8>>> {
        routes
            .into_iter()
            .map(|(path, body)| (path, vec![body]))
            .collect()
    }

    /// Serve `routes`: the nth request for a path gets its nth body, and
    /// the last body from then on.
    fn serve(listener: tokio::net::TcpListener, routes: HashMap<String, Vec<Vec<u8>>>) {
        let routes = Arc::new(std::sync::Mutex::new(routes));
        tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = listener.accept().await else {
                    return;
                };
                let routes = Arc::clone(&routes);
                tokio::spawn(async move {
                    let mut buf = vec![0_u8; 4096];
                    let mut read = 0;
                    while !buf[..read].windows(4).any(|w| w == b"\r\n\r\n") {
                        match socket.read(&mut buf[read..]).await {
                            Ok(0) | Err(_) => return,
                            Ok(n) => read += n,
                        }
                    }
                    let request = String::from_utf8_lossy(&buf[..read]);
                    let path = request.split_whitespace().nth(1).unwrap_or("/").to_string();
                    let body = {
                        let mut routes = routes.lock().unwrap();
                        routes.get_mut(&path).map(|bodies| {
                            if bodies.len() > 1 {
                                bodies.remove(0)
                            } else {
                                bodies[0].clone()
                            }
                        })
                    };
                    let (status, body) = match body {
                        Some(body) => ("200 OK", body),
                        None => ("404 Not Found", Vec::new()),
                    };
                    let head = format!(
                        "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = socket.write_all(head.as_bytes()).await;
                    let _ = socket.write_all(&body).await;
                });
            }
        });
    }
}
