# Changelog

## 4.1.12

- **Cover, tags and chapters in every download:** files came out bare, so music and video players showed no artwork or title. ytd now adds the video's thumbnail as the cover, its title, channel, date, link and description as tags, and its chapters. The cover goes into MP4 and MP3 only, because webm can't hold one; a trimmed clip gets no chapters, since the full video's chapter times would be wrong in it. It is on by default: turn it off under settings → **downloads** (**add cover, tags and chapters**), or with `--no-embed` for one CLI run. While this runs the job shows **embedding**. If the cover can't be added, the file is saved with its tags and chapters but no cover, and the row says **saved without cover**; if the tags can't, it is saved bare and says so. Either way the job no longer fails over it. Jobs queued by an earlier version keep downloading bare files.
- **A paste button in the link box:** while the box is empty, a clipboard sits at its right end. Clicking it pastes the first link found in what you copied and fetches it at once; with no link copied, a toast says so. It turns into the **×** once the box holds text. ⌘V and Ctrl+V work as before.
- **The CLI bar no longer says "0 B/1 B":** until a download's size is known (while yt-dlp starts, and for the whole of a trim), the bar showed 0% of "1 B" with an eta of 0 seconds. It now shows a spinner and the bytes so far, and becomes a bar once the size is known.
- **For contributors:** `src/gui.rs` (3,647 lines) is now `src/gui/`, split into seven files. Nothing changes for users.

## 4.1.11

- **"ytd" leads the title:** the header said "danted4/ytd" with the version beside it, and clicking any of it went back to the downloads. It now reads **ytd**, large, then "v4.1.11 · by danted4" small and dim, centred beside it. **ytd** goes back to the downloads; the version opens that exact release on GitHub, and **danted4** opens the author's GitHub profile. Both light up on hover and show where they go. The window title is unchanged.

## 4.1.10

- **GitHub and Discord in a bar along the bottom:** a thin bar under the window, with a thin rule above it, says where to report a problem and where to talk about ytd: **GitHub** opens the issues page and **Discord** opens an invite to ytd's server that anyone can join, each with its mark and name, lit on hover. Toasts now sit above the bar instead of over it. The marks are Simple Icons' (CC0), drawn in code at the screen's scale.

## 4.1.9

- **The update toast shows its progress:** while a new ytd version downloaded, the toast kept saying "starting" with a sliding bar, even as the downloaded size grew. The download never switched it to "downloading" (torrenter does, and ytd's tool installs did). It now does once the download answers, so the bar fills with the size, then shows "verifying" before the restart banner.
- **A retried download starts its bar over:** when a download (the app update, or a tool) was retried after a dropped connection or a release caught mid-refresh, the bar stayed at the fraction the failed try had reached while the size counted up from zero. It now goes back to "starting" with an empty bar. A download whose server sends no length shows the size downloaded so far.

## 4.1.8

- **ffmpeg installs on Windows and Linux while a new build is published:** ytd took ffmpeg from the newest [FFmpeg-Builds/FFmpeg-Builds](https://github.com/FFmpeg-Builds/FFmpeg-Builds) release (formerly BtbN/FFmpeg-Builds). Each daily build there first publishes a dated `autobuild-…` release and refreshes the rolling `latest` release an hour or more later; in between, the install failed with "release autobuild-… has no ffmpeg-master-latest-win64-gpl.zip" and ytd kept using the ffmpeg already on the computer. ytd now asks for the `latest` release by its tag, the only one with those file names. That release is itself re-uploaded file by file, so an install that finds a file missing or not matching its checksum tries once more 30 s later.

## 4.1.7

- **restart now restarts in place on macOS:** after an update, ytd started the new version as a second app and then quit, so a second ytd icon appeared in the Dock for a moment. The new version now replaces the running process, as torrenter does, and keeps the same icon. Windows and Linux still start a new process and exit. Before restarting, ytd checks the new version's signature; if it does not verify, or a download has not stopped in time, **restart now** says so and the paused downloads resume instead.

## 4.1.6

- **Trims no longer lose audio at the end:** a trim makes ffmpeg re-encode the video while it streams the audio from YouTube. On a long video this takes minutes, and YouTube could reset the audio connection partway; ffmpeg then ended the audio there, kept the video to the end, and reported success. The file went silent 20 to 60 s before its end (seen on Windows with three different ffmpeg builds). ffmpeg now reconnects and carries on where it stopped.
- **A short trim is caught:** after a trim, ytd compares the audio and video lengths with ffprobe (mp4, mkv and webm). If the audio ends more than a second early, ytd renames the file "<name> (short audio)" and downloads it once more. If the new file's audio is as long as the marked one's, the video's own audio track is simply shorter: the new file is kept and the marked one removed. If it is still short but by a different amount, the job fails with that reason and keeps the longer file under the marked name, instead of passing as done; trying the job again downloads it again.
- **ytd always uses its own ffmpeg:** before, an ffmpeg already on the computer (on PATH, or Homebrew's) was used instead, so results depended on whatever build that was (one Windows machine used a 2024 snapshot). ytd now installs its own on the next start, in the GUI and the CLI. Until it has, and whenever that install fails (for example offline), the installed one keeps working: the app starts with it at once and says why it is being used.

## 4.1.5

- **The link moves into the preview:** once a video's preview shows, its link is shown in the tile and the link box empties for the next one. A long link keeps both ends, cut to the tile's width; hover shows the whole link and a click copies it. A link typed while the preview loaded is kept.
- **The preview stays while you fetch the next link:** it stays until the next preview replaces it, or you add it to the queue or dismiss it. A next link that fails, or isn't a link, shows its error above the preview. **×** and Esc clear the box and cancel a fetch, but keep the preview.
- **add to queue** and **dismiss** look like buttons: each has its own background and a border that lights up on hover, **add to queue** in the theme colour. Before, they shared the tile's background and read as plain text.

## 4.1.4

- **Empty queue:** an empty queue shows one line in the middle of the window, as in torrenter, without the "queue (0)" header. "no jobs match that search" is centred too.
- **One keychain prompt when signing in:** picking a browser in the sign-in card tested it on the refused video, then fetched that video a second time, so macOS asked for the keychain twice. The test's result is now shown directly, also when signing in from settings while the card is open. A test that ends after you fetched another link no longer brings the old one back. Choose **Always Allow** in that prompt, or macOS asks again for every video.
- **Sign-in hints per OS:** under the browser choices, ytd says what the OS will ask for: the keychain password on macOS, the lock and the encryption of Chromium browsers on Windows, the desktop keyring on Linux. The readme covers the same.
- **Clearer sign-in errors:** on Windows, a locked browser's message says to quit it from the system tray too, and to use Firefox or a cookies.txt file if it then reports encrypted cookies. When Safari's cookies can't be read ("operation not permitted" or "permission denied"), ytd now asks for Full Disk Access instead of showing yt-dlp's raw message or saying Safari is locked.
- **A cookies.txt that lasts:** the import button's tip and the readme explain how to export from a private window so the cookies don't go stale.

## 4.1.3

- **× in the link box:** it sits 8 px inside the box's right edge, like torrenter's file icon, instead of about 32 px in.

## 4.1.2

- **The macOS app updates itself:** with auto-update on, `ytd.app` now installs a new version in place, as torrenter does: it replaces the binary inside the app, stamps the new version into `Info.plist` and signs the app again. Before, the app only showed "ytd X is available". 4.1.0 and 4.1.1 still only announce it, so install 4.1.2 by hand once. An install that can't write its own folder (an app run from Downloads before it is moved, a read-only volume, or a user without write access) still only announces a new version. If the app can't be signed again, the update says so and where to download it.
- **Update progress and restart banner:** a new version downloads with a progress toast, then a banner reads "vX is on disk · restart to run it" with **restart now** and **later**. **restart now** pauses running downloads (they come back paused), saves, and starts the new version as a new process; the window stays responsive meanwhile. If it can't start, the paused downloads resume. **later** hides the banner, and the new version runs from the next start.

## 4.1.1

- **update tools only downloads what is out of date:** pressing it now asks GitHub for the latest release of each tool and downloads only the ones that are missing (including a missing ffprobe), behind, or without a recorded version. When everything is current it says "tools are up to date" instead of downloading yt-dlp, ffmpeg and deno again. The check runs only when you press it. On Windows and Linux, ffmpeg counts as behind once its build is 30 days old, as with auto-update, since its publisher releases daily. If a release can't be looked up, that tool is still tried and the others update. `ytd tools update` works the same way; `ytd tools update --force` re-installs everything as before.

## 4.1.0

- **Update 4.0.x by hand once:** 4.0.0 and 4.0.1 find this release through GitHub's redirect but refuse to install it, because its download links name the new repository, so their auto-update fails. Download 4.1.0 from the [release page](https://github.com/danted4/ytd/releases/latest) once; updates work again from 4.1.0 on.
- **New name: ytd.** The repository is now `danted4/ytd` (renamed from `rustYTD`), and the header, window title and CLI show `danted4/ytd v4.1.0`. The binaries, `ytd.app` and the settings folder were already called ytd.
- **New default download folder:** `Downloads/ytd` instead of `Downloads/rustYTD` (`Downloads/ytd-downloads` if a file named `ytd`, such as the CLI, is already there). A folder you chose yourself is kept; downloads paused in 4.0.x resume in their old folder. A download folder that is a file now fails with a clear message.
- **New icon:** a "Y" sitting in the download tray, in torrenter's shape and ytd's coral colours.
- **Download folder on the main page:** the folder sits under the link box, as in torrenter. Click it to choose another one.
- **Link box:** it has a border that lights up on hover and focus, and a **×** that clears it. The × or Esc starts over, also while a preview is loading. **dismiss** now clears the link too.
- **Queue search:** filter downloads by title, link, folder, type, date or status.
- **No more stuck 0%:** a new download shows **starting** with a sliding bar until the transfer begins, instead of an empty bar. A trimmed download, which has no size until it ends, keeps a sliding bar. **merging** and **converting** now show while ffmpeg finishes a file (yt-dlp reports them on stderr, which ytd did not read before).
- Long titles in the queue are cut short instead of running under the buttons.
- **macOS window glass:** the window is frosted, as in torrenter, with a **window tint** setting (0–100%, 60% by default, 100% in fullscreen). Windows and Linux stay opaque.
- **Settings is a page:** the cog opens it with tabs for appearance, downloads, YouTube sign-in and updates; the title or **← settings** goes back. The download folder moved to the main page. Settings are saved in order off the window's thread, and quitting waits for a save still in flight.
- **ffmpeg on macOS without Homebrew:** on a Mac with no ffmpeg, ytd installs its own static build from [danted4/ffmpeg-macos](https://github.com/danted4/ffmpeg-macos) (Apple silicon and Intel, checked against the release's SHA256SUMS). It is installed only when no ffmpeg is found: a Mac that already has one, such as Homebrew's, keeps using it.

## 4.0.1

- The GUI header, the window title and the CLI start with the `danted4/rustYTD v4.0.1` signature, as in torrenter.
- The repository is now `danted4/rustYTD` (renamed from `nodeytd`). Self-update now checks it directly (v4.0.0 reached it through GitHub's redirect).

## 4.0.0

A full rewrite in Rust that replaces the Node CLI.

- **Desktop GUI (egui):** paste a link and get a preview with thumbnail, title, channel and duration. Choose merged mp4, mp3, video only or a single file, then the quality, a file name and trim times.
- **Download queue:** parallel downloads with a limit in settings (default 2). Pause keeps the partial file and resume continues from it. Stop cancels and removes partial files, which live in a per-download folder so a finished file is never deleted. The list is saved between runs.
- **CLI:** keeps the Node CLI's interactive prompts, and adds `ytd get`, `ytd formats` and `ytd tools`.
- **No manual setup:** yt-dlp, ffmpeg (Windows and Linux) and deno are installed on first run from their GitHub releases and checked against the published SHA-256 sums. On macOS, install ffmpeg with `brew install ffmpeg`.
- **YouTube sign-in:** when YouTube asks to "confirm you're not a bot", ytd offers the browsers installed on the computer and uses that browser's YouTube cookies. Each choice is tested before it is saved, with plain-words reasons when one fails. The cookies are only passed for YouTube links. A cookies.txt import works with any browser. CLI: `ytd cookies …`, `--cookies-from`, `--cookies`.
- **Auto-update toggle (off by default):** updates ytd itself and the tools it manages.
- **Settings:** download folder (default `Downloads/rustYTD`), downloads at once, five colour themes, tool versions and "update tools".
- **Trimming:** only the chosen section is downloaded (`--download-sections`), instead of downloading the whole video and trimming it afterwards.
- **Releases:** Windows x64, macOS (Apple silicon and Intel, with an `.app` bundle) and Linux x64, with `SHA256SUMS`.

## 3.0.0

- Upgraded `@distube/ytdl-core` to v5 so downloads work again. Requires Node 26+.

## 2.0.0 and earlier

- Node CLI built on `@distube/ytdl-core`.
