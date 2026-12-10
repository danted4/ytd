//! Running yt-dlp: video info (`-J`) and downloads with live progress.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use anyhow::{bail, Context, Result};
use serde::Deserialize;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::Command;

use crate::progress::{
    DownloadPaused, DownloadStopped, ProgressHandle, CONVERTING, DOWNLOADING, EMBEDDING, MERGING,
    STARTING,
};
use crate::request::{common_args, is_youtube_url, DownloadKind, DownloadRequest};
use crate::tools::ToolPaths;

#[derive(Clone, Debug, Default, Deserialize)]
pub struct Thumbnail {
    pub url: String,
    #[serde(default)]
    pub width: Option<u32>,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct Format {
    pub format_id: String,
    #[serde(default)]
    pub ext: String,
    #[serde(default)]
    pub vcodec: Option<String>,
    #[serde(default)]
    pub acodec: Option<String>,
    #[serde(default)]
    pub height: Option<u32>,
    #[serde(default)]
    pub fps: Option<f64>,
    #[serde(default)]
    pub abr: Option<f64>,
    #[serde(default)]
    pub tbr: Option<f64>,
    #[serde(default)]
    pub filesize: Option<u64>,
    #[serde(default)]
    pub filesize_approx: Option<u64>,
    #[serde(default)]
    pub format_note: Option<String>,
}

fn real_codec(codec: &Option<String>) -> bool {
    codec
        .as_deref()
        .is_some_and(|c| !c.is_empty() && c != "none")
}

impl Format {
    pub fn has_video(&self) -> bool {
        real_codec(&self.vcodec)
    }

    pub fn has_audio(&self) -> bool {
        real_codec(&self.acodec)
    }

    pub fn size(&self) -> Option<u64> {
        self.filesize.or(self.filesize_approx)
    }

    fn short_codec(codec: &Option<String>) -> String {
        codec
            .as_deref()
            .and_then(|c| c.split('.').next())
            .unwrap_or("")
            .to_string()
    }

    /// `1080p60 · mp4 · avc1 · 120.3 MB` / `129 kbps · m4a · mp4a`.
    pub fn label(&self) -> String {
        let mut parts = Vec::new();
        if self.has_video() {
            let mut res = self
                .height
                .map(|h| format!("{h}p"))
                .unwrap_or_else(|| self.format_note.clone().unwrap_or_default());
            if let Some(fps) = self.fps.filter(|fps| *fps > 30.5) {
                res.push_str(&format!("{}", fps.round() as u32));
            }
            parts.push(res);
        } else if let Some(abr) = self.abr.or(self.tbr) {
            parts.push(format!("{} kbps", abr.round() as u32));
        }
        parts.push(self.ext.clone());
        if self.has_video() {
            parts.push(Self::short_codec(&self.vcodec));
        }
        if self.has_audio() && !self.has_video() {
            parts.push(Self::short_codec(&self.acodec));
        }
        if self.format_id.ends_with("-drc") {
            parts.push("stable volume".to_string());
        }
        if let Some(size) = self.size() {
            parts.push(crate::progress::format_size(size));
        }
        parts.retain(|part| !part.is_empty());
        parts.join(" · ")
    }
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct VideoInfo {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub uploader: Option<String>,
    #[serde(default)]
    pub duration: Option<f64>,
    #[serde(default)]
    pub thumbnail: Option<String>,
    #[serde(default)]
    pub thumbnails: Vec<Thumbnail>,
    #[serde(default)]
    pub webpage_url: Option<String>,
    #[serde(default)]
    pub formats: Vec<Format>,
}

impl VideoInfo {
    /// Video streams to offer, best first. A merge to mp4 offers only mp4
    /// video (as the Node CLI did), so the merge never re-encodes.
    pub fn video_choices(&self, kind: DownloadKind) -> Vec<&Format> {
        let mut list: Vec<&Format> = self
            .formats
            .iter()
            .filter(|f| match kind {
                DownloadKind::Merged => f.has_video() && !f.has_audio() && f.ext == "mp4",
                DownloadKind::Video => f.has_video() && !f.has_audio(),
                DownloadKind::Single => f.has_video() && f.has_audio(),
                DownloadKind::Audio => false,
            })
            .collect();
        list.sort_by(|a, b| {
            let key = |f: &Format| {
                (
                    f.height.unwrap_or(0),
                    f.fps.unwrap_or(0.0) as u32,
                    f.tbr.unwrap_or(0.0) as u64,
                )
            };
            key(b).cmp(&key(a))
        });
        list
    }

    /// Audio streams to offer, best first. A merge offers only m4a.
    pub fn audio_choices(&self, kind: DownloadKind) -> Vec<&Format> {
        let mut list: Vec<&Format> = self
            .formats
            .iter()
            .filter(|f| match kind {
                DownloadKind::Merged => f.has_audio() && !f.has_video() && f.ext == "m4a",
                DownloadKind::Audio => f.has_audio() && !f.has_video(),
                _ => false,
            })
            .collect();
        list.sort_by(|a, b| {
            // Regular tracks before "stable volume" (DRC) ones, then by bitrate.
            let key = |f: &Format| {
                (
                    !f.format_id.ends_with("-drc"),
                    (f.abr.or(f.tbr).unwrap_or(0.0) * 10.0) as u64,
                )
            };
            key(b).cmp(&key(a))
        });
        list
    }

    pub fn format(&self, id: &str) -> Option<&Format> {
        self.formats.iter().find(|f| f.format_id == id)
    }

    /// A JPEG thumbnail around 480 px wide (decoders for it are small and
    /// it is quick to fetch), else whatever yt-dlp lists as the main one.
    pub fn thumbnail_url(&self) -> Option<String> {
        let jpg = |t: &&Thumbnail| {
            let path = t.url.split('?').next().unwrap_or("");
            path.ends_with(".jpg")
        };
        self.thumbnails
            .iter()
            .filter(jpg)
            .filter(|t| t.width.is_none_or(|w| w <= 720))
            .max_by_key(|t| t.width.unwrap_or(0))
            .map(|t| t.url.clone())
            .or_else(|| self.thumbnail.clone())
    }

    pub fn duration_text(&self) -> String {
        let Some(total) = self.duration else {
            return String::new();
        };
        let total = total.round() as u64;
        let (h, m, s) = (total / 3600, (total % 3600) / 60, total % 60);
        if h > 0 {
            format!("{h}:{m:02}:{s:02}")
        } else {
            format!("{m}:{s:02}")
        }
    }
}

fn command(tools: &ToolPaths, args: Vec<OsString>) -> Command {
    let mut cmd = Command::new(&tools.ytdlp);
    cmd.args(args)
        .env("PYTHONIOENCODING", "utf-8")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    #[cfg(windows)]
    {
        // CREATE_NO_WINDOW: no console flashes up behind the GUI.
        cmd.creation_flags(0x0800_0000);
    }
    #[cfg(unix)]
    {
        // Own process group, so `kill_tree` reaches yt-dlp's inner process.
        cmd.process_group(0);
    }
    cmd
}

/// End yt-dlp and everything it started. The release builds are
/// single-file PyInstaller apps: a launcher runs the real yt-dlp as a child,
/// and killing only the launcher leaves that child downloading.
async fn kill_tree(child: &mut tokio::process::Child) {
    if let Some(pid) = child.id() {
        #[cfg(windows)]
        {
            let _ = Command::new("taskkill")
                .args(["/T", "/F", "/PID", &pid.to_string()])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .creation_flags(0x0800_0000)
                .status()
                .await;
        }
        #[cfg(unix)]
        {
            let _ = Command::new("kill")
                .args(["-KILL", "--", &format!("-{pid}")])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .await;
        }
    }
    let _ = child.kill().await;
    let _ = child.wait().await;
}

/// The most useful line of yt-dlp's stderr for an error message.
fn error_line(stderr: &str) -> String {
    let lines: Vec<&str> = stderr
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    lines
        .iter()
        .rev()
        .find(|line| line.starts_with("ERROR:"))
        .or(lines.last())
        .map(|line| line.trim_start_matches("ERROR:").trim().to_string())
        .unwrap_or_else(|| "yt-dlp failed".to_string())
}

/// `yt-dlp -J` for one video.
pub async fn fetch_info(tools: &ToolPaths, url: &str) -> Result<VideoInfo> {
    let mut args = common_args(tools, url);
    args.extend(["-J", "--no-playlist", "--no-warnings", "--"].map(OsString::from));
    args.push(url.into());
    let output = command(tools, args)
        .output()
        .await
        .with_context(|| format!("failed to run {}", tools.ytdlp.display()))?;
    if !output.status.success() {
        bail!("{}", error_line(&String::from_utf8_lossy(&output.stderr)));
    }
    let info: VideoInfo =
        serde_json::from_slice(&output.stdout).context("yt-dlp returned unexpected JSON")?;
    if info.formats.is_empty() {
        bail!("no downloadable formats found");
    }
    Ok(info)
}

/// A short public video used to check a sign-in when no URL is at hand.
pub const COOKIE_TEST_URL: &str = "https://www.youtube.com/watch?v=jNQXAC9IVRw";

/// The link a sign-in test runs on for `url`: the sign-in is only sent to
/// YouTube, so other links are tested on a short public YouTube video.
pub fn cookie_test_url(url: &str) -> &str {
    if is_youtube_url(url) {
        url
    } else {
        COOKIE_TEST_URL
    }
}

/// Try `source` on `url` (see [`cookie_test_url`]) before saving it. On success it returns the video's
/// info, so the caller can show it without a second run (each run reads the
/// browser's cookies, which on macOS can mean another keychain prompt). The
/// error is a plain-words reason (locked, encrypted, not signed in…) ready
/// to show the user.
pub async fn test_cookies(
    tools: &ToolPaths,
    source: &crate::cookies::CookieSource,
    url: &str,
) -> std::result::Result<VideoInfo, String> {
    let mut with_cookies = tools.clone();
    with_cookies.cookies = Some(source.clone());
    fetch_info(&with_cookies, cookie_test_url(url))
        .await
        .map_err(|error| crate::cookies::explain(source, &format!("{error:#}")))
}

/// `yt-dlp --version`.
pub async fn version(tools: &ToolPaths) -> Result<String> {
    let output = command(tools, vec!["--version".into()]).output().await?;
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
}

#[derive(Debug, PartialEq)]
enum Line {
    Progress {
        downloaded: u64,
        total: Option<u64>,
        /// `total` is yt-dlp's running estimate (fragmented streams), not
        /// the real size: it moves as fragments arrive.
        estimated: bool,
        speed: Option<f64>,
        eta: Option<u64>,
        format: String,
    },
    Postprocess {
        started: bool,
        name: String,
    },
    /// `before_dl`: extraction is over and the transfer begins.
    Start,
    File(PathBuf),
    Other,
}

fn num<T: std::str::FromStr>(token: Option<&str>) -> Option<T> {
    token
        .filter(|t| *t != "NA" && *t != "None")
        .and_then(|t| t.parse().ok())
}

fn parse_line(line: &str) -> Line {
    let line = line.trim_end_matches(['\r', '\n']);
    if let Some(rest) = line.strip_prefix("[ytd-file] ") {
        return Line::File(PathBuf::from(rest.trim()));
    }
    if line.starts_with("[ytd-start]") {
        return Line::Start;
    }
    if let Some(rest) = line.strip_prefix("[ytd-pp] ") {
        let mut tokens = rest.split_whitespace();
        let started = tokens.next() == Some("started");
        let name = tokens.next().unwrap_or("").to_string();
        return Line::Postprocess { started, name };
    }
    if let Some(rest) = line.strip_prefix("[ytd] ") {
        let tokens: Vec<&str> = rest.split_whitespace().collect();
        let get = |i: usize| tokens.get(i).copied();
        let downloaded = num::<f64>(get(0)).map(|v| v as u64).unwrap_or(0);
        let exact = num::<f64>(get(1)).map(|v| v as u64).filter(|v| *v > 0);
        let estimate = num::<f64>(get(2)).map(|v| v as u64).filter(|v| *v > 0);
        return Line::Progress {
            downloaded,
            total: exact.or(estimate),
            estimated: exact.is_none() && estimate.is_some(),
            speed: num::<f64>(get(3)),
            eta: num::<f64>(get(4)).map(|v| v as u64),
            format: get(5).unwrap_or("").to_string(),
        };
    }
    Line::Other
}

/// The status a line moves a download to. The job stays `starting` (a
/// sliding bar) through extraction and the YouTube check, and becomes
/// `downloading` at the first sign of the transfer: the `before_dl` marker or
/// a progress line, whichever comes first.
fn status_for(line: &Line, started: bool) -> Option<&'static str> {
    match line {
        Line::Start | Line::Progress { .. } if !started => Some(DOWNLOADING),
        Line::Postprocess {
            started: true,
            name,
        } => match name.as_str() {
            "Merger" => Some(MERGING),
            "ExtractAudio" | "VideoConvertor" | "VideoRemuxer" => Some(CONVERTING),
            name if is_embed_step(name) => Some(EMBEDDING),
            _ => None,
        },
        _ => None,
    }
}

/// The steps that write the cover and tags into the finished file, as yt-dlp
/// names them (without the "FFmpeg" prefix).
fn is_embed_step(name: &str) -> bool {
    matches!(name, "EmbedThumbnail" | "Metadata")
}

/// What a retry leaves out after an embed step failed.
/// Ordered: `Everything` includes `Cover`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Dropped {
    Cover,
    Everything,
}

impl Dropped {
    /// The step that was running when yt-dlp failed. `ThumbnailsConvertor`
    /// (from `--convert-thumbnails`) runs before the transfer, so it only
    /// counts while it is still running, not for a later failure.
    fn after(step: &str) -> Option<Self> {
        match step {
            "EmbedThumbnail" | "ThumbnailsConvertor" => Some(Self::Cover),
            "Metadata" => Some(Self::Everything),
            _ => None,
        }
    }

    fn note(self) -> &'static str {
        match self {
            Self::Cover => SAVED_WITHOUT_COVER,
            Self::Everything => SAVED_BARE,
        }
    }
}

/// yt-dlp failed inside an embed step.
#[derive(Debug)]
struct EmbedFailed {
    message: String,
    dropped: Dropped,
}

impl std::fmt::Display for EmbedFailed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for EmbedFailed {}

/// Shown with a job whose cover could not be added.
pub const SAVED_WITHOUT_COVER: &str = "saved without cover";
/// Shown with a job whose tags could not be added (the cover goes too).
pub const SAVED_BARE: &str = "saved without cover, tags or chapters";

/// Byte counts per stream (a merge downloads video, then audio).
#[derive(Default)]
struct Totals {
    /// format id -> (downloaded, total, total is an estimate)
    streams: BTreeMap<String, (u64, u64, bool)>,
}

impl Totals {
    fn update(&mut self, format: String, downloaded: u64, total: Option<u64>, estimated: bool) {
        let entry = self.streams.entry(format).or_default();
        entry.0 = downloaded;
        if let Some(total) = total {
            entry.1 = total;
            entry.2 = estimated;
        }
    }

    fn downloaded(&self) -> u64 {
        self.streams.values().map(|(d, _, _)| d).sum()
    }

    fn total(&self, expected: u64) -> u64 {
        let known: u64 = self.streams.values().map(|(_, t, _)| t).sum();
        known.max(expected)
    }

    fn estimated(&self) -> bool {
        self.streams.values().any(|(_, _, estimated)| *estimated)
    }
}

/// How much shorter than the video a trimmed file's audio may be before it
/// counts as cut off (encoders pad the two streams by a few frames).
const SHORT_AUDIO_SLACK: f64 = 1.0;

/// Run one download and return the final file. Pause and stop kill yt-dlp
/// and come back as [`DownloadPaused`] / [`DownloadStopped`]; a later run
/// with the same request continues from yt-dlp's `.part` files.
///
/// A trim is always checked, also when yt-dlp found the file already there:
/// when its audio ends well before its video, the audio connection may have
/// dropped while ffmpeg re-encoded (ffmpeg still exits 0). The file is
/// renamed "<name> (short audio).<ext>" and downloaded once more. A new
/// file whose audio is as long as the marked one's means the video's own
/// audio track is shorter: it is kept and the marked one removed. Still
/// short by a different amount: the job fails, keeping the longer file
/// under the marked name. A known-short file never stays under the final
/// name, so a retry after a failure, or a resume after a pause, always
/// downloads or checks again.
pub async fn download(
    tools: &ToolPaths,
    request: &DownloadRequest,
    progress: &ProgressHandle,
) -> Result<PathBuf> {
    let mut dropped = None;
    let file = download_checked(tools, request, progress, &mut dropped).await?;
    // Only once the file is final: a trim check can still reject it.
    if let Some(dropped) = dropped {
        progress.set_note(dropped.note());
    }
    Ok(file)
}

/// [`download`] without the closing note; `dropped` says what an embed retry
/// left out.
async fn download_checked(
    tools: &ToolPaths,
    request: &DownloadRequest,
    progress: &ProgressHandle,
    dropped: &mut Option<Dropped>,
) -> Result<PathBuf> {
    let mut request = request.clone();
    let request = &mut request;
    let mut cover = true;
    for attempt in 0..2 {
        if attempt > 0 {
            progress.set_status(STARTING);
            progress.set_position(0);
            progress.set_length(0);
        }
        let file = loop {
            match download_once(tools, request, progress, cover).await {
                Ok(file) => break file,
                // Run again without what failed. When the media is already
                // complete in the job's folder yt-dlp prints no progress, so
                // the sizes shown so far are kept.
                Err(error) if *dropped != Some(Dropped::Everything) => {
                    let Some(failed) = error.downcast_ref::<EmbedFailed>() else {
                        return Err(error);
                    };
                    match failed.dropped {
                        Dropped::Cover => cover = false,
                        Dropped::Everything => request.embed = false,
                    }
                    *dropped = Some(dropped.map_or(failed.dropped, |d| d.max(failed.dropped)));
                    progress.set_status(STARTING);
                }
                Err(error) => return Err(error),
            }
        };
        if !request.trim().is_set() {
            return Ok(file);
        }
        let marked = short_audio_name(&file);
        let Some(now) = controlled(progress, audio_shortfall(tools, &file)).await? else {
            let _ = std::fs::remove_file(&marked);
            return Ok(file);
        };
        if !marked.exists() {
            // First short result: keep it aside (marked) and fetch again.
            std::fs::rename(&file, &marked)
                .with_context(|| format!("failed to rename {}", file.display()))?;
            continue;
        }
        // An earlier try of this job was short too (this run, or one before
        // a pause or a failure): compare the two.
        let earlier = controlled(progress, audio_shortfall(tools, &marked)).await?;
        let same = earlier.is_some_and(|e| (e.audio - now.audio).abs() <= SHORT_AUDIO_SLACK);
        if same {
            let _ = std::fs::remove_file(&marked);
            return Ok(file);
        }
        if earlier.is_some_and(|e| e.audio >= now.audio) {
            let _ = std::fs::remove_file(&file);
        } else {
            std::fs::rename(&file, &marked)
                .with_context(|| format!("failed to rename {}", file.display()))?;
        }
        bail!(
            "the trimmed file's audio stops {:.0} s before its video, at a different point on each try: the connection to YouTube likely dropped while ffmpeg re-encoded. The longer file was kept as {}. Try again, or trim a shorter part.",
            now.gap(),
            marked.display()
        );
    }
    bail!("the trimmed file's audio stopped early twice; try again")
}

/// Where a trim whose audio came out short is kept: "<name> (short
/// audio).<ext>" beside it.
fn short_audio_name(file: &Path) -> PathBuf {
    let stem = file
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let name = match file.extension() {
        Some(ext) => format!("{stem} (short audio).{}", ext.to_string_lossy()),
        None => format!("{stem} (short audio)"),
    };
    file.with_file_name(name)
}

/// Run `work`, but give up when the job is paused or stopped meanwhile.
async fn controlled<T>(
    progress: &ProgressHandle,
    work: impl std::future::Future<Output = T>,
) -> Result<T> {
    tokio::pin!(work);
    let mut ticker = tokio::time::interval(Duration::from_millis(150));
    loop {
        tokio::select! {
            value = &mut work => return Ok(value),
            _ = ticker.tick() => progress.check_control()?,
        }
    }
}

/// A trimmed file whose audio ends before its video.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Shortfall {
    video: f64,
    audio: f64,
}

impl Shortfall {
    fn gap(&self) -> f64 {
        self.video - self.audio
    }
}

/// The lengths of `file`'s video and audio when the audio ends more than
/// [`SHORT_AUDIO_SLACK`] before the video. `None` when it is fine, the file
/// has no audio or no video, or ffprobe can't tell (a check that can't run
/// never fails a download).
async fn audio_shortfall(tools: &ToolPaths, file: &Path) -> Option<Shortfall> {
    let ffprobe = tools
        .ffmpeg_dir()
        .join(crate::tools::exe_for(std::env::consts::OS, "ffprobe"));
    let mut cmd = Command::new(&ffprobe);
    cmd.args([
        "-v",
        "error",
        "-show_entries",
        "stream=codec_type,duration:stream_tags=DURATION:stream_disposition=attached_pic",
        "-of",
        "json",
    ])
    .arg(file)
    .stdin(Stdio::null())
    .stdout(Stdio::piped())
    .stderr(Stdio::null())
    .kill_on_drop(true);
    #[cfg(windows)]
    {
        cmd.creation_flags(0x0800_0000);
    }
    let output = tokio::time::timeout(Duration::from_secs(60), cmd.output())
        .await
        .ok()?
        .ok()?;
    if !output.status.success() {
        return None;
    }
    shortfall(&String::from_utf8_lossy(&output.stdout))
}

/// [`audio_shortfall`] on ffprobe's JSON. mp4 has a per-stream `duration`;
/// mkv and webm only a `DURATION` tag ("00:14:30.000000000").
fn shortfall(probe: &str) -> Option<Shortfall> {
    #[derive(Deserialize)]
    struct Probe {
        #[serde(default)]
        streams: Vec<Stream>,
    }
    #[derive(Deserialize)]
    struct Stream {
        codec_type: Option<String>,
        duration: Option<String>,
        #[serde(default)]
        tags: BTreeMap<String, String>,
        #[serde(default)]
        disposition: BTreeMap<String, u8>,
    }
    let probe: Probe = serde_json::from_str(probe).ok()?;
    let longest = |kind: &str| {
        probe
            .streams
            .iter()
            .filter(|stream| stream.codec_type.as_deref() == Some(kind))
            // An embedded cover is a "video" stream too.
            .filter(|stream| stream.disposition.get("attached_pic") != Some(&1))
            .filter_map(|stream| {
                let tag = stream
                    .tags
                    .iter()
                    .find(|(key, _)| key.eq_ignore_ascii_case("duration"))
                    .and_then(|(_, value)| clock_seconds(value));
                stream
                    .duration
                    .as_deref()
                    .and_then(|d| d.parse::<f64>().ok())
                    .or(tag)
            })
            .fold(None, |best: Option<f64>, d| {
                Some(best.map_or(d, |b| b.max(d)))
            })
    };
    let found = Shortfall {
        video: longest("video")?,
        audio: longest("audio")?,
    };
    (found.gap() > SHORT_AUDIO_SLACK).then_some(found)
}

/// "00:14:30.000000000" (h:mm:ss.frac) in seconds.
fn clock_seconds(value: &str) -> Option<f64> {
    let mut seconds = 0.0;
    for part in value.trim().split(':') {
        seconds = seconds * 60.0 + part.parse::<f64>().ok()?;
    }
    seconds.is_finite().then_some(seconds)
}

/// One yt-dlp run: the final file.
async fn download_once(
    tools: &ToolPaths,
    request: &DownloadRequest,
    progress: &ProgressHandle,
    cover: bool,
) -> Result<PathBuf> {
    if tokio::fs::metadata(&request.dir)
        .await
        .is_ok_and(|meta| !meta.is_dir())
    {
        bail!(
            "{} is a file, not a folder: choose another download folder (CLI: --dir)",
            request.dir.display()
        );
    }
    tokio::fs::create_dir_all(&request.dir)
        .await
        .with_context(|| format!("failed to create {}", request.dir.display()))?;
    let mut child = command(tools, request.ytdlp_args_with(tools, cover))
        .spawn()
        .with_context(|| format!("failed to run {}", tools.ytdlp.display()))?;
    let stdout = child.stdout.take().context("no stdout")?;
    let stderr = child.stderr.take().context("no stderr")?;

    let expected = if request.trim().is_set() {
        0
    } else {
        request.expected_size
    };
    if expected > 0 {
        progress.set_length(expected);
    }
    // Progress and the output path come on stdout; yt-dlp writes the
    // postprocessor lines ([ytd-pp]) and errors to stderr, so read both.
    let mut out_lines = BufReader::new(stdout).lines();
    // stderr is read as bytes: a line that is not UTF-8 (a legacy-codepage
    // file name on Windows) must not stop the draining, or yt-dlp blocks on
    // a full pipe and the job hangs.
    // Dropped (closing the pipe) at EOF or on a read error.
    let mut err_reader = Some(BufReader::new(stderr));
    let mut err_buf: Vec<u8> = Vec::new();
    let mut out_open = true;
    let mut stderr = String::new();
    let mut started = false;
    let mut last_step: Option<String> = None;
    let mut totals = Totals::default();
    let mut file: Option<PathBuf> = None;
    let mut ticker = tokio::time::interval(Duration::from_millis(150));
    while out_open || err_reader.is_some() {
        let line = tokio::select! {
            line = out_lines.next_line(), if out_open => {
                match line.context("failed to read yt-dlp output")? {
                    Some(line) => line,
                    None => {
                        out_open = false;
                        continue;
                    }
                }
            }
            // Cancel safe: bytes read before another branch wins stay in
            // err_buf and the next call goes on from there.
            read = async {
                match err_reader.as_mut() {
                    Some(reader) => reader.read_until(b'\n', &mut err_buf).await,
                    None => Ok(0),
                }
            }, if err_reader.is_some() => {
                match read {
                    Ok(0) | Err(_) => {
                        err_reader = None;
                        continue;
                    }
                    Ok(_) => {
                        let line = String::from_utf8_lossy(&err_buf)
                            .trim_end_matches(['\r', '\n'])
                            .to_string();
                        err_buf.clear();
                        stderr.push_str(&line);
                        stderr.push('\n');
                        line
                    }
                }
            }
            _ = ticker.tick() => {
                if let Err(error) = progress.check_control() {
                    kill_tree(&mut child).await;
                    drop(out_lines);
                    drop(err_reader);
                    // A stop can land while a pause is still killing yt-dlp:
                    // look at the flags again, stop wins.
                    let stopped = crate::progress::is_stopped(&error)
                        || progress
                            .check_control()
                            .err()
                            .is_some_and(|e| crate::progress::is_stopped(&e));
                    if stopped {
                        let request = request.clone();
                        let _ = tokio::task::spawn_blocking(move || remove_partials(&request)).await;
                        bail!(DownloadStopped);
                    }
                    bail!(DownloadPaused);
                }
                continue;
            }
        };
        let parsed = parse_line(&line);
        if let Some(status) = status_for(&parsed, started) {
            started = true;
            progress.set_status(status);
        }
        match parsed {
            Line::Progress {
                downloaded,
                total,
                estimated,
                speed,
                eta,
                format,
            } => {
                totals.update(format, downloaded, total, estimated);
                progress.set_estimated(totals.estimated());
                progress.set_length(totals.total(expected));
                progress.set_position(totals.downloaded());
                progress.set_rate(speed, eta);
            }
            Line::File(path) => file = Some(path),
            Line::Postprocess { started, name } => last_step = started.then_some(name),
            Line::Start | Line::Other => {}
        }
    }
    let status = child.wait().await.context("yt-dlp did not exit")?;
    if !status.success() {
        let message = error_line(&stderr);
        if let Some(dropped) = last_step
            .as_deref()
            .and_then(Dropped::after)
            .filter(|_| request.embed)
        {
            bail!(EmbedFailed { message, dropped });
        }
        bail!("{message}");
    }
    let file = file.context("yt-dlp finished without reporting the output file")?;
    // The final file has been moved out; drop the job's (now empty) folder.
    let request = request.clone();
    let _ = tokio::task::spawn_blocking(move || remove_partials(&request)).await;
    Ok(file)
}

/// A stopped download is abandoned: delete its partial files (a paused one
/// keeps them so it can resume). They all live in the job's own folder
/// (`DownloadRequest::partial_dir`), so only that folder is removed: files
/// in the download folder itself are never touched. Windows can release
/// file handles a moment after the process tree is gone, so retry briefly.
/// Blocking: call it from a blocking task or thread.
pub fn remove_partials(request: &DownloadRequest) {
    let dir = request.partial_dir();
    for _ in 0..10 {
        match std::fs::remove_dir_all(&dir) {
            Ok(()) => break,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => break,
            Err(_) => std::thread::sleep(Duration::from_millis(300)),
        }
    }
    // Only succeeds once no other job has partial files left.
    if let Some(parts) = dir.parent() {
        let _ = std::fs::remove_dir(parts);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request_in(dir: &std::path::Path, name: &str, kind: DownloadKind) -> DownloadRequest {
        DownloadRequest {
            url: "u".into(),
            title: "t".into(),
            kind,
            video_format: Some("137".into()),
            audio_format: Some("140".into()),
            name: name.into(),
            dir: dir.to_path_buf(),
            trim_start: None,
            trim_end: None,
            expected_size: 0,
            embed: false,
        }
    }

    fn files_in(dir: &std::path::Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn an_embedded_cover_is_not_the_video() {
        // mp3 with a cover: the cover is the only "video" stream.
        let mp3 = r#"{"streams":[{"codec_type":"audio","duration":"600.0"},{"codec_type":"video","duration":"900.0","disposition":{"attached_pic":1}}]}"#;
        assert_eq!(shortfall(mp3), None);
        // mp4 with a cover that reports a longer duration than the video.
        let mp4 = r#"{"streams":[{"codec_type":"video","duration":"870.0","disposition":{"attached_pic":0}},{"codec_type":"audio","duration":"870.0"},{"codec_type":"video","duration":"990.0","disposition":{"attached_pic":1}}]}"#;
        assert_eq!(shortfall(mp4), None);
    }

    #[test]
    fn short_audio_is_found_from_ffprobe_json() {
        let probe = |video: &str, audio: &str| {
            format!(
                r#"{{"streams":[{{"codec_type":"video",{video}}},{{"codec_type":"audio",{audio}}}]}}"#
            )
        };
        // The Windows reproduction: audio 812.97 s against 870 s of video.
        let found = shortfall(&probe(
            r#""duration":"870.000000""#,
            r#""duration":"812.971995""#,
        ))
        .unwrap();
        assert!((found.gap() - 57.03).abs() < 0.01);
        // Encoder padding is not a cut.
        assert_eq!(
            shortfall(&probe(
                r#""duration":"870.000000""#,
                r#""duration":"870.009796""#
            )),
            None
        );
        assert_eq!(
            shortfall(&probe(r#""duration":"870.0""#, r#""duration":"869.5""#)),
            None
        );
        // mkv/webm: no per-stream duration, only the DURATION tag.
        let found = shortfall(&probe(
            r#""tags":{"DURATION":"00:14:30.000000000"}"#,
            r#""tags":{"DURATION":"00:14:00.500000000"}"#,
        ))
        .unwrap();
        assert!((found.gap() - 29.5).abs() < 0.001);
        // No audio (VIDEO), no video (MP3) or no lengths: nothing to compare.
        assert_eq!(
            shortfall(r#"{"streams":[{"codec_type":"video","duration":"870"}]}"#),
            None
        );
        assert_eq!(
            shortfall(r#"{"streams":[{"codec_type":"audio","duration":"812"}]}"#),
            None
        );
        assert_eq!(
            shortfall(&probe(r#""duration":"N/A""#, r#""duration":"N/A""#)),
            None
        );
        assert_eq!(shortfall("not json"), None);
    }

    #[test]
    fn remove_partials_deletes_only_the_jobs_folder() {
        let dir = tempfile::tempdir().unwrap();
        // Finished files that share the job's name must survive, whatever
        // their extension: a video `Song.mp4` next to an mp3 job `Song`.
        for file in ["Song.mp4", "Song.m4a", "Song.f137.mp4", "Song.final.mp4"] {
            std::fs::write(dir.path().join(file), b"x").unwrap();
        }
        let song = request_in(dir.path(), "Song", DownloadKind::Audio);
        let other = request_in(dir.path(), "Other", DownloadKind::Merged);
        for request in [&song, &other] {
            let parts = request.partial_dir();
            std::fs::create_dir_all(&parts).unwrap();
            std::fs::write(parts.join(format!("{}.m4a.part", request.name)), b"x").unwrap();
        }
        std::fs::write(song.partial_dir().join("Song.webm"), b"x").unwrap();

        remove_partials(&song);
        assert!(!song.partial_dir().exists());
        assert!(other.partial_dir().exists(), "another job's partials stay");
        assert_eq!(
            files_in(dir.path()),
            [
                ".ytd-parts",
                "Song.f137.mp4",
                "Song.final.mp4",
                "Song.m4a",
                "Song.mp4"
            ]
        );

        remove_partials(&other);
        assert_eq!(
            files_in(dir.path()),
            ["Song.f137.mp4", "Song.final.mp4", "Song.m4a", "Song.mp4"],
            "the empty parts folder goes too"
        );
        remove_partials(&other); // nothing left: no error, no change
    }

    #[test]
    fn parses_progress_lines() {
        assert_eq!(
            parse_line("[ytd] 1024 4096 NA 512.5 6 137"),
            Line::Progress {
                downloaded: 1024,
                total: Some(4096),
                estimated: false,
                speed: Some(512.5),
                eta: Some(6),
                format: "137".into()
            }
        );
        // Estimate used when the exact total is unknown.
        assert_eq!(
            parse_line("[ytd] 10 NA 2000.0 NA NA 140"),
            Line::Progress {
                downloaded: 10,
                total: Some(2000),
                estimated: true,
                speed: None,
                eta: None,
                format: "140".into()
            }
        );
        assert_eq!(
            parse_line("[ytd-pp] started Merger"),
            Line::Postprocess {
                started: true,
                name: "Merger".into()
            }
        );
        assert_eq!(
            parse_line("[ytd-file] C:\\out\\a b.mp4\r"),
            Line::File(PathBuf::from("C:\\out\\a b.mp4"))
        );
        assert_eq!(parse_line("[youtube] Extracting URL"), Line::Other);
    }

    #[tokio::test]
    async fn a_file_as_the_folder_gets_a_clear_error() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("ytd");
        std::fs::write(&file, b"binary").unwrap();
        let tools = ToolPaths {
            ytdlp: dir.path().join("yt-dlp"),
            ffmpeg: dir.path().join("ffmpeg"),
            deno: None,
            cookies: None,
        };
        let request = DownloadRequest {
            url: "https://example.com/v".into(),
            title: "clip".into(),
            kind: DownloadKind::Merged,
            video_format: None,
            audio_format: None,
            name: "clip".into(),
            dir: file.clone(),
            trim_start: None,
            trim_end: None,
            expected_size: 0,
            embed: false,
        };
        let err = download(&tools, &request, &ProgressHandle::Hidden)
            .await
            .unwrap_err()
            .to_string();
        assert!(err.contains(&file.display().to_string()), "{err}");
        assert!(err.contains("is a file, not a folder"), "{err}");
        assert!(err.contains("--dir"), "{err}");
    }

    /// Writes an executable test script and waits until it can be run.
    ///
    /// On Linux, exec fails with ETXTBSY (os error 26) while any process
    /// holds the file open for writing. A test thread that forks a child
    /// while this one is writing the script hands that child a copy of the
    /// write descriptor until the child execs. So the script starts with a
    /// probe line, and it is run with `--ytd-test-probe` until exec works.
    /// Once one exec works, no write descriptor remains, and none can
    /// appear because the file is never opened for writing again.
    #[cfg(unix)]
    fn write_script(path: &std::path::Path, body: &str) {
        use std::os::unix::fs::PermissionsExt;
        let body = body
            .strip_prefix("#!/bin/sh\n")
            .expect("test scripts start with #!/bin/sh");
        std::fs::write(
            path,
            format!("#!/bin/sh\n[ \"$1\" = --ytd-test-probe ] && exit 0\n{body}"),
        )
        .unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
        for _ in 0..200 {
            match std::process::Command::new(path)
                .arg("--ytd-test-probe")
                .status()
            {
                Ok(status) => {
                    assert!(status.success(), "probe of {} failed", path.display());
                    return;
                }
                Err(err) if err.raw_os_error() == Some(26) => {
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
                Err(err) => panic!("cannot run {}: {err}", path.display()),
            }
        }
        panic!("{} stayed busy (ETXTBSY)", path.display());
    }

    /// Fake yt-dlp and ffprobe for the short-audio checks: each yt-dlp run
    /// writes the next audio length from `lengths` into `clip.mp4`, and
    /// ffprobe reports 870 s of video and that audio length.
    #[cfg(unix)]
    fn short_audio_fakes(lengths: &[&str]) -> (tempfile::TempDir, ToolPaths, DownloadRequest) {
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("out");
        let bin = dir.path().join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::write(dir.path().join("lengths"), lengths.join("\n") + "\n").unwrap();
        let root = dir.path().display();
        let ytdlp = dir.path().join("yt-dlp");
        write_script(
            &ytdlp,
            &format!(
                "#!/bin/sh\n\
                 n=$(cat '{root}/count' 2>/dev/null || echo 0); n=$((n+1)); echo $n > '{root}/count'\n\
                 mkdir -p '{root}/out'\n\
                 sed -n \"${{n}}p\" '{root}/lengths' > '{root}/out/clip.mp4'\n\
                 echo '[ytd-file] {root}/out/clip.mp4'\n"
            ),
        );
        let ffprobe = bin.join("ffprobe");
        write_script(
            &ffprobe,
            "#!/bin/sh\n\
             for a; do f=$a; done\n\
             printf '{\"streams\":[{\"codec_type\":\"video\",\"duration\":\"870\"},{\"codec_type\":\"audio\",\"duration\":\"%s\"}]}' \"$(cat \"$f\")\"\n",
        );
        let tools = ToolPaths {
            ytdlp,
            ffmpeg: bin.join("ffmpeg"),
            deno: None,
            cookies: None,
        };
        let request = DownloadRequest {
            url: "https://example.com/v".into(),
            title: "clip".into(),
            kind: DownloadKind::Merged,
            video_format: None,
            audio_format: None,
            name: "clip".into(),
            dir: out,
            trim_start: Some(18.0),
            trim_end: None,
            expected_size: 0,
            embed: false,
        };
        (dir, tools, request)
    }

    /// Two short results cut at different points fail the job and keep the
    /// longer one under the marked name only; trying again downloads anew.
    #[cfg(unix)]
    #[tokio::test]
    async fn short_audio_fails_then_a_retry_downloads_again() {
        let (_dir, tools, request) = short_audio_fakes(&["800", "820", "870"]);
        let progress = ProgressHandle::Hidden;
        let error = download(&tools, &request, &progress).await.unwrap_err();
        let final_file = request.dir.join("clip.mp4");
        let marked = request.dir.join("clip (short audio).mp4");
        assert!(
            format!("{error:#}").contains("clip (short audio).mp4"),
            "{error:#}"
        );
        assert!(
            !final_file.exists(),
            "a known-short file must not keep the final name"
        );
        assert_eq!(std::fs::read_to_string(&marked).unwrap().trim(), "820");
        // Retrying the job downloads again (third length: whole audio).
        assert_eq!(
            download(&tools, &request, &progress).await.unwrap(),
            final_file
        );
        assert!(!marked.exists());
    }

    /// A source whose own audio is shorter gives the same length twice: kept.
    #[cfg(unix)]
    #[tokio::test]
    async fn short_audio_that_repeats_is_the_source() {
        let (_dir, tools, request) = short_audio_fakes(&["850", "850.4"]);
        let file = download(&tools, &request, &ProgressHandle::Hidden)
            .await
            .unwrap();
        assert_eq!(std::fs::read_to_string(&file).unwrap().trim(), "850.4");
        assert!(!request.dir.join("clip (short audio).mp4").exists());
    }

    /// A fake yt-dlp that floods stderr with more than a pipe buffer of
    /// bytes that are not UTF-8, reports a merge there, and then the file.
    /// The download must drain it all and finish (it used to hang).
    #[cfg(unix)]
    #[tokio::test]
    async fn non_utf8_stderr_does_not_hang_and_merging_shows() {
        let dir = tempfile::tempdir().unwrap();
        let script = dir.path().join("yt-dlp");
        write_script(
            &script,
            "#!/bin/sh\n\
             echo '[ytd-start] 18'\n\
             i=0; while [ $i -lt 3000 ]; do printf 'warn \\377\\376 legacy name %04d xxxxxxxxxxxxxxxxxxxx\\n' $i >&2; i=$((i+1)); done\n\
             echo '[ytd] 100 100 NA 50 0 18'\n\
             echo '[ytd-pp] started Merger' >&2\n\
             echo '[ytd-file] /tmp/out.mp4'\n",
        );
        let tools = ToolPaths {
            ytdlp: script,
            ffmpeg: dir.path().join("ffmpeg"),
            deno: None,
            cookies: None,
        };
        let request = DownloadRequest {
            url: "https://example.com/v".into(),
            title: "clip".into(),
            kind: DownloadKind::Merged,
            video_format: None,
            audio_format: None,
            name: "clip".into(),
            dir: dir.path().join("out"),
            trim_start: None,
            trim_end: None,
            expected_size: 0,
            embed: false,
        };
        let snapshot = std::sync::Arc::new(crate::progress::JobSnapshot::default());
        let progress = ProgressHandle::Gui(std::sync::Arc::clone(&snapshot));
        let file = tokio::time::timeout(
            Duration::from_secs(20),
            download(&tools, &request, &progress),
        )
        .await
        .expect("download hung")
        .unwrap();
        assert_eq!(file, PathBuf::from("/tmp/out.mp4"));
        assert_eq!(snapshot.status(), MERGING, "stderr postprocess line seen");
    }

    /// A fake yt-dlp in the shape of yt-dlp 2026.12.06's real output:
    /// ThumbnailsConvertor runs before the transfer, the embed steps after
    /// it. `fail_on` makes the run fail inside that step when its flag is
    /// passed; a run that finds the media already there prints no progress.
    #[cfg(unix)]
    fn embed_fake(
        fail_on: &str,
        fail_flag: &str,
    ) -> (tempfile::TempDir, ToolPaths, DownloadRequest) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().display();
        let script = dir.path().join("yt-dlp");
        write_script(
            &script,
            &format!(
                "#!/bin/sh\n\
                 echo \"$*\" >> '{root}/runs'\n\
                 echo '[ytd-start] 18'\n\
                 echo '[ytd-pp] started ThumbnailsConvertor' >&2\n\
                 echo '[ytd-pp] finished ThumbnailsConvertor' >&2\n\
                 if [ ! -e '{root}/have' ]; then echo '[ytd] 100 100 NA 50 0 18'; touch '{root}/have'; fi\n\
                 for a; do if [ \"$a\" = '{fail_flag}' ]; then\n\
                 [ '{fail_on}' = - ] || echo '[ytd-pp] started {fail_on}' >&2\n\
                 echo 'ERROR: Postprocessing: it broke' >&2; exit 1; fi; done\n\
                 echo '[ytd-file] /tmp/out.mp4'\n"
            ),
        );
        let tools = ToolPaths {
            ytdlp: script,
            ffmpeg: dir.path().join("ffmpeg"),
            deno: None,
            cookies: None,
        };
        let request = DownloadRequest {
            url: "https://example.com/v".into(),
            title: "clip".into(),
            kind: DownloadKind::Merged,
            video_format: None,
            audio_format: None,
            name: "clip".into(),
            dir: dir.path().join("out"),
            trim_start: None,
            trim_end: None,
            expected_size: 0,
            embed: true,
        };
        (dir, tools, request)
    }

    #[cfg(unix)]
    fn runs(dir: &tempfile::TempDir) -> Vec<String> {
        std::fs::read_to_string(dir.path().join("runs"))
            .unwrap()
            .lines()
            .map(str::to_string)
            .collect()
    }

    /// A failed cover: run again without it, keeping tags and chapters and
    /// the sizes shown, and end "saved without cover".
    #[cfg(unix)]
    #[tokio::test]
    async fn a_failed_cover_saves_the_file_without_it() {
        let (dir, tools, request) = embed_fake("EmbedThumbnail", "--embed-thumbnail");
        let snapshot = std::sync::Arc::new(crate::progress::JobSnapshot::default());
        let progress = ProgressHandle::Gui(std::sync::Arc::clone(&snapshot));
        let file = download(&tools, &request, &progress).await.unwrap();
        assert_eq!(file, PathBuf::from("/tmp/out.mp4"));
        assert_eq!(snapshot.note().as_deref(), Some(SAVED_WITHOUT_COVER));
        assert_eq!(
            snapshot.total.load(std::sync::atomic::Ordering::Relaxed),
            100
        );
        let runs = runs(&dir);
        assert_eq!(runs.len(), 2);
        assert!(!runs[1].contains("--embed-thumbnail"), "{}", runs[1]);
        assert!(runs[1].contains("--embed-metadata"), "{}", runs[1]);
    }

    /// Failed tags: run again with nothing embedded.
    #[cfg(unix)]
    #[tokio::test]
    async fn failed_tags_save_the_file_bare() {
        let (dir, tools, request) = embed_fake("Metadata", "--embed-metadata");
        let snapshot = std::sync::Arc::new(crate::progress::JobSnapshot::default());
        let progress = ProgressHandle::Gui(std::sync::Arc::clone(&snapshot));
        download(&tools, &request, &progress).await.unwrap();
        assert_eq!(snapshot.note().as_deref(), Some(SAVED_BARE));
        let runs = runs(&dir);
        assert_eq!(runs.len(), 2);
        assert!(!runs[1].contains("--embed-"), "{}", runs[1]);
    }

    /// A failure after ThumbnailsConvertor has finished, with no step
    /// running (a dropped connection during the transfer), is a plain
    /// failure, not an embed one.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_failure_after_a_finished_embed_step_is_not_retried() {
        let (dir, tools, request) = embed_fake("-", "--embed-thumbnail");
        let error = download(&tools, &request, &ProgressHandle::Hidden)
            .await
            .unwrap_err();
        assert!(format!("{error:#}").contains("it broke"), "{error:#}");
        assert_eq!(runs(&dir).len(), 1);
    }

    /// A job queued without embedding is never retried.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_job_without_embedding_is_not_retried() {
        let (dir, tools, mut request) = embed_fake("EmbedThumbnail", "--newline");
        request.embed = false;
        download(&tools, &request, &ProgressHandle::Hidden)
            .await
            .unwrap_err();
        assert_eq!(runs(&dir).len(), 1);
    }

    #[test]
    fn embed_steps_show_as_embedding() {
        for name in ["EmbedThumbnail", "Metadata"] {
            let line = Line::Postprocess {
                started: true,
                name: name.into(),
            };
            assert_eq!(status_for(&line, true), Some(EMBEDDING), "{name}");
        }
        // Runs before the transfer: must not hide "downloading".
        let convert = Line::Postprocess {
            started: true,
            name: "ThumbnailsConvertor".into(),
        };
        assert_eq!(status_for(&convert, true), None);
    }

    #[test]
    fn start_marker_parses() {
        assert_eq!(parse_line("[ytd-start] 137+140"), Line::Start);
        assert_eq!(parse_line("[ytd-start] mp4\r"), Line::Start);
    }

    #[test]
    fn stays_starting_until_the_transfer_begins() {
        let progress = |downloaded| Line::Progress {
            downloaded,
            total: Some(100),
            estimated: false,
            speed: None,
            eta: None,
            format: "18".into(),
        };
        let merger = Line::Postprocess {
            started: true,
            name: "Merger".into(),
        };
        // Extraction noise changes nothing; the marker starts the download;
        // later progress keeps it; the merge shows as merging.
        let lines = [Line::Other, Line::Start, progress(10), progress(50), merger];
        let mut started = false;
        let mut seen = Vec::new();
        for line in &lines {
            let status = status_for(line, started);
            started |= status.is_some();
            seen.push(status);
        }
        assert_eq!(seen, [None, Some(DOWNLOADING), None, None, Some(MERGING)]);
        // Without the marker the first progress line starts it.
        assert_eq!(status_for(&progress(1), false), Some(DOWNLOADING));
        assert_eq!(
            status_for(
                &Line::Postprocess {
                    started: true,
                    name: "ExtractAudio".into()
                },
                true
            ),
            Some(CONVERTING)
        );
        assert_eq!(
            status_for(
                &Line::Postprocess {
                    started: false,
                    name: "Merger".into()
                },
                true
            ),
            None,
            "a finished postprocessor leaves the status alone"
        );
    }

    #[test]
    fn totals_add_streams_and_respect_expected() {
        let mut totals = Totals::default();
        totals.update("137".into(), 50, Some(100), true);
        assert_eq!(
            totals.total(150),
            150,
            "expected covers the audio not yet started"
        );
        assert!(totals.estimated());
        totals.update("137".into(), 50, Some(100), false);
        totals.update("140".into(), 10, Some(60), false);
        assert!(!totals.estimated());
        assert_eq!(totals.downloaded(), 60);
        assert_eq!(totals.total(150), 160);
    }

    #[test]
    fn error_line_prefers_error_prefix() {
        let stderr = "WARNING: x\nERROR: [youtube] abc: Video unavailable\n\n";
        assert_eq!(error_line(stderr), "[youtube] abc: Video unavailable");
        assert_eq!(error_line("just this"), "just this");
        assert_eq!(error_line(""), "yt-dlp failed");
    }

    fn sample() -> VideoInfo {
        let json = r#"{
            "id": "x", "title": "T", "duration": 3725.4,
            "thumbnails": [
                {"url": "https://i.ytimg.com/vi/x/hqdefault.jpg?sqp=1", "width": 480},
                {"url": "https://i.ytimg.com/vi/x/maxresdefault.webp", "width": 1280},
                {"url": "https://i.ytimg.com/vi/x/default.jpg", "width": 120}
            ],
            "formats": [
                {"format_id": "sb0", "ext": "mhtml", "vcodec": "none", "acodec": "none"},
                {"format_id": "140", "ext": "m4a", "vcodec": "none", "acodec": "mp4a.40.2", "abr": 129.5, "filesize": 3000000},
                {"format_id": "251", "ext": "webm", "vcodec": "none", "acodec": "opus", "abr": 140.0},
                {"format_id": "137", "ext": "mp4", "vcodec": "avc1.640028", "acodec": "none", "height": 1080, "fps": 30},
                {"format_id": "299", "ext": "mp4", "vcodec": "avc1.64002a", "acodec": "none", "height": 1080, "fps": 60},
                {"format_id": "248", "ext": "webm", "vcodec": "vp9", "acodec": "none", "height": 1080},
                {"format_id": "18", "ext": "mp4", "vcodec": "avc1.42001E", "acodec": "mp4a.40.2", "height": 360}
            ]
        }"#;
        serde_json::from_str(json).unwrap()
    }

    #[test]
    fn choices_follow_the_node_cli_rules() {
        let info = sample();
        let ids = |list: Vec<&Format>| list.iter().map(|f| f.format_id.clone()).collect::<Vec<_>>();
        assert_eq!(
            ids(info.video_choices(DownloadKind::Merged)),
            ["299", "137"]
        );
        assert_eq!(
            ids(info.video_choices(DownloadKind::Video)),
            ["299", "137", "248"]
        );
        assert_eq!(ids(info.video_choices(DownloadKind::Single)), ["18"]);
        assert_eq!(ids(info.audio_choices(DownloadKind::Merged)), ["140"]);
        assert_eq!(ids(info.audio_choices(DownloadKind::Audio)), ["251", "140"]);
    }

    #[test]
    fn labels_thumbnail_and_duration() {
        let info = sample();
        assert_eq!(info.format("299").unwrap().label(), "1080p60 · mp4 · avc1");
        assert_eq!(
            info.format("140").unwrap().label(),
            "130 kbps · m4a · mp4a · 2.86 MB"
        );
        assert_eq!(
            info.thumbnail_url().as_deref(),
            Some("https://i.ytimg.com/vi/x/hqdefault.jpg?sqp=1")
        );
        assert_eq!(info.duration_text(), "1:02:05");
    }
}
