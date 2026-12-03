# Handoff: Better Bing Wallpaper

Notes for the next agent working on this repo. Last updated 2026-12-03, at v1.2.0.

## Where things stand

- The app is a Windows tray app in Rust (iced 0.14). It downloads Bing's picture of the day, sets it as the wallpaper, lets you browse past pictures with their location and photographer, and lets you favourite pictures and export them as a ZIP archive. The README is the user-facing description; read it first.
- **v1.2.0 is published** on GitHub (`rohithvishaal/BetterBingWallpaper`, tag `v1.2.0`) as the latest release. The asset is `better-bing-wallpaper.exe`. v1.1.0 (commit `6016460`) was the first version with the self-updater; v1.0.0 (commit `5c09321`) has no updater. The user confirmed the installed copy updated itself from 1.1.0 to 1.2.0 through the real GitHub release.
- **The user's installed copy** is the published exe at `%LOCALAPPDATA%\Programs\BetterBingWallpaper\better-bing-wallpaper.exe`. The startup entry (`HKCU\Software\Microsoft\Windows\CurrentVersion\Run`, value `BingWallpapers`) runs it with `--background`. It self-updates from GitHub releases.
- **The user's data:**
  - pictures in `%USERPROFILE%\Pictures\wallpapers` as `bing_YYYY-MM-DD.jpg` plus a `.json` sidecar each;
  - settings in `%LOCALAPPDATA%\bing-wall\settings.txt`;
  - favourites in `%LOCALAPPDATA%\bing-wall\favourites.txt` (`YYYY-MM-DD` dates, one per line);
  - the thumbnail cache in `%LOCALAPPDATA%\bing-wall\cache`.
- **Nothing is in progress.** The working tree is clean after the `v1.2.0` release.

## Working rules the user set

- **One fix at a time, with the advisor.** Before building, get the advisor's design input. After building, test it with a test that could fail, then present the result to the advisor before moving on. Ask for a final advisor review when everything is done. The user said "dont be lazy": they want thorough, verified work.
- **Never commit, push or publish without the user's explicit yes.** Approval for one release does not carry over to the next.
- **Keep memory use low.** CPU rendering (tiny-skia) is the default, at about 30-40 MB.
- **README style.** Plain, specific, ASCII only. Before rewriting it, the user had the agent read Wikipedia's "Signs of AI writing" page: avoid puffery, vague claims and AI tics, and state what was and was not tested.
- **No personal data in published artifacts.** `build.ps1` remaps the home folder out of the exe's embedded paths. Before a release, scan the exe for the Windows user name.

## Build

- **Toolchain:** Rust with the GNU toolchain (`stable-x86_64-pc-windows-gnu`) and WinLibs MinGW. No Visual Studio.
- **Command:** `.\build.ps1`. Run it directly in PowerShell; nesting it in `powershell -Command` fails on the execution policy. It sets `RUSTUP_TOOLCHAIN`, `PATH` and `RUSTFLAGS="--remap-path-prefix=$env:USERPROFILE=~"`.
- **Output:** `target\release\better-bing-wallpaper.exe`, about 10.3 MB. A full release build takes about 1.5 min.
- **Stop the app first.** A running copy from `target\release` locks the exe and the build fails to replace it. The installed copy lives elsewhere, so it does not block builds.
- **Developer builds never self-update.** `update::can_self_update()` returns false inside `target\release` or `target\debug`, and Settings says so.

## Code map

A longer walk-through with Mermaid diagrams, written for a junior Rust engineer, is [docs/CODEBASE_GUIDE.md](docs/CODEBASE_GUIDE.md) (line numbers as of v1.2.0). It started as a Claude Doc for v1.1.0, which is no longer updated. When the code changes, update the guide's line numbers in the same commit; search for the function names it cites.

`src/main.rs` (~2,600 lines) holds the iced app: state, messages, update and view.
- **Startup:**
  - `main()`: the single-instance check, `--background` and `--restarted` flags, and the renderer choice (`gpu` setting).
  - `App::new()`: loads `favourites` (`data::load_favourites()`) and cached heart icon handles (`sys::heart_rgba`), resumes an interrupted move (`move_from`), runs `update::clean_up()` synchronously, then starts the scan, cache prune and update check.
- **Update loop:**
  - `update()` wraps `update_inner()` and repaints the right pane: it bumps `detail_epoch` once if the message changes the pane or the status changed. See "Rendering quirks".
  - `busy()` covers `syncing`, `moving`, `applying > 0` (a counter), `choosing_folder`, `cache_dialog_open`, `export_dialog_open` and `exporting`. `maybe_install()` installs only when auto-update is on, the window is hidden, the state is `UpdateState::Ready` and nothing is busy. Every path that ends a busy period calls `maybe_install()`.
  - `UpdateState`: `Idle` -> `Checking` -> `Downloading` -> `Ready(version, path)`. Every path out returns to `Idle`. Turning auto-update off discards `Ready` (deletes `.new`). Results that arrive while it is off are thrown away.
  - Missed-wallpaper catch-up: `apply_missed()` on the first scan after startup; `note_applied()` after every successful `WallpaperSet`. `last_applied` always stores the newest date on disk, never an older manually picked one. A missing key means first run on this version, so nothing is applied; an empty folder stores `0000-00-00`.
  - Favourites & export: `ToggleFavourite(date)` persists via `data::save_favourites()` and, on `Tab::Favourites`, keeps the nearest surviving neighbour selected. `SwitchTab` filters via `rebuild_options()` / `refilter()`. `ExportFavourites` opens `rfd::FileDialog::save_file()` off the UI thread, runs `data::export_favourites_zip()`, and displays `export_status` at the bottom of the left sidebar (`EXPORT_BAR_H`, subtracted from `viewport_height()` and clamped via `clamp_scroll()`, auto-cleared after 10 s or via `DismissExportStatus`). `ChoosePicturesDir` is blocked while exporting.
- **Folder changes:**
  - `PicturesDirChosen` -> probe + count + rfd Yes/No/Cancel (in a task) -> `MoveAnswer` -> `move_stream` worker -> `MoveDone(old, new, old_there, result)`. `old_there` is checked in the worker, never on the UI thread.
  - Cache folder: `CacheDirChosen` -> probe in a task -> `CacheDirChecked`.
- **Views:** `sidebar()` (header, `All`/`Favourites` tab bar + `Export ZIP`, progress bar, filters, `hero()` orange current-wallpaper card, `grid()`, and optional `export_status` bottom bar), `detail()` (right pane with 16:9-sized preview + heart overlay; preview images built with `Handle::from_bytes`), `settings_view()`.
- **Background streams:** `sync_stream()`, `move_stream()`, `ticker()` (10-minute tick: sync if 2 h old or the last attempt failed; update check once a day), `tray_worker()`.

`src/data.rs` (~1,050 lines) covers files, Bing, the cache, settings, favourites and ZIP export.
- **Pictures:** `scan()` reads pictures and sidecars. `parse_copyright()` splits Bing's copyright into place and photographer.
- **Sync:** `sync()` queries Bing's `HPImageArchive` with `idx=0` and `idx=7` (n=8), which covers 15 days, the most Bing serves.
  - A cheap completeness check comes first. Then it probes the folder (`check_picture_dir`) before downloading anything.
  - Downloads try 4K (UHD), then 1920x1080. Old pictures without a sidecar are matched to the feed by exact UHD byte size.
  - `SyncReport.folder` is set when the folder is the problem. The app then says "Can't save to the picture folder." instead of "Can't reach Bing".
- **Downloads:** `download()` writes to `<target>.jpg.<pid>.part` and rejects empty or short bodies. ureq itself errors on a short `Content-Length` body and strips the header after gzip.
- **Thumbnails:** a priority queue with 2 worker threads (`set_view`, `score`, `request_thumb` -> `ThumbOutcome::{Ready, Dropped, Failed}`). `cached()` writes thumbnails (PNG, rounded corners baked in) and previews (JPEG, 1600x900) through unique `.tmp` names.
- **Cache safety:** `is_cache_file()` is strict, so clearing or pruning never deletes non-app files. `prune_cache()` keeps the 200 newest previews.
- **Moves:** `move_pictures()` / `move_file()` rename, or copy to `.part` then rename, then delete the source; a source that can't be deleted counts as "copied". A sidecar follows only if its picture moved. `clean_stale_parts()` removes only the app's own `.part` files older than 10 minutes.
- **Settings & Favourites:** `setting_str` / `set_setting_str` read and write `key=value` lines under `SETTINGS_LOCK`; `load_favourites` / `save_favourites` store sorted `YYYY-MM-DD` dates under `FAVOURITES_LOCK`. Both use `write_atomic` (`temp_sibling` + `sync_all` + `rename_retry`, falling back to a plain write). Keys: `gpu`, `autoupdate`, `pictures_dir`, `cache_dir`, `move_from`, `last_applied`.
- **ZIP export:** `export_favourites_zip()` (`zip` crate with `default-features = false`, `Stored` compression) writes to a `.part` temp file, flushes with `sync_all`, and renames via `rename_retry`.

`src/update.rs` is the self-updater.
- **`check()`:** asks the GitHub `releases/latest` API, requires the asset named exactly `better-bing-wallpaper.exe`, a `browser_download_url` starting with `https://github.com/`, and a `sha256:` digest.
- **`download()`:** writes `<exe>.new` and verifies the SHA-256 and the size.
- **`install()`:** renames the exe to `.old` and `.new` into its place, using `rename_with_retry` (10 tries at 200 ms, for antivirus locks). It is called synchronously on the UI thread on purpose: moving it off reopens the busy-gate race.
- **`clean_up()`:** removes `.old` and `.new`.

`src/sys.rs` holds the Win32 helpers:
- wallpaper registry and `SystemParametersInfo`;
- the single-instance mutex, plus a named event so a second launch shows the window; `already_running_after_wait` waits up to 30 s after a restart;
- autostart (Run value `BingWallpapers`), `restart_self`, `start_new_copy`, `pictures_folder` (`SHGetKnownFolderPath`), `trim_memory`, and `icon_rgba` / `heart_rgba`.

## Rendering quirks (tiny-skia, the default renderer)

- **Images aren't clipped.** tiny-skia ignores clipping for images, so an opaque overlay is drawn above the scrolling grid.
- **Rounded corners are baked in.** tiny-skia ignores image border radius, so the corners are rounded in the thumbnail PNGs themselves.
- **Text changes can leave old glyph edges behind.** The right pane's background is nudged by 1/255 (`detail_epoch % 2`) to force a full repaint. Bump it at most once per update, because two bumps cancel out.
- **Judge repaint problems from enlarged crops.** Crop the region and scale it 3x with nearest-neighbour before deciding there's no leftover text.

## Testing approach

There is no permanent test suite. What worked:
- **Temporary unit tests** in a `#[cfg(test)] mod temp_..._test` marked `// TEMP-TEST`, run with `cargo test --release <name> -- --nocapture`, then deleted. Examples: a local `TcpListener` serving truncated bodies; a file held with `share_mode(0)`; 8 threads writing settings.
  - Prove each test can fail: remove the lock or the retry and watch it fail.
  - After removing the module, grep the sources and the exe bytes for `TEMP-`.
- **UI tests on a throwaway copy:**
  - Set `LOCALAPPDATA` to a temp folder whose `bing-wall\settings.txt` points `pictures_dir` at temp copies of real pictures.
  - Block Bing with `HTTPS_PROXY=HTTP_PROXY=ALL_PROXY=http://127.0.0.1:9` (add `NO_PROXY=localhost,127.0.0.1` for a local server).
  - Drive the app with `SetCursorPos`/`mouse_event`. Take screenshots of the DWM extended frame bounds (attribute 9) with a DPI-aware process.
  - At the default window size (1774x1128 physical, 150% scaling): Settings button (584, 91), Auto-update switch (1696, 588), Set as wallpaper (1216, 1053), first grid row y=547, x=118 / 323 / 528.
- **The wallpaper and the Run key are global.** They change even with a redirected `LOCALAPPDATA`. Save the wallpaper path before tests and restore it with `SystemParametersInfo(0x14, 0, path, 3)`. Never click "Start with Windows" in a test copy.
- **Testing the updater** needs a newer release or a temporary hook. v1.1.0 was tested against a local stand-in for GitHub's release API through temporary `BBW_UPDATE_URL` / `BBW_VERSION` hooks marked `// TEMP-HOOK`. These were removed before release, and the exe was checked for the string `BBW_`. Repeat that pattern if needed, and remove the hooks again.
- **A slow network share:** use an unrouted address such as `\\198.51.100.7\pics`. Don't probe it yourself first: Windows caches the failure and the app then fails fast.

## Releasing

1. Bump `version` in `Cargo.toml`, then commit after the user approves.
2. Do a clean build of the app crate from that commit: `cargo clean --release -p better-bing-wallpaper`, then `.\build.ps1`.
3. Check the DLL imports with `objdump -p <exe> | Select-String "DLL Name"`; they should be Windows DLLs only. Scan the exe bytes, ASCII and UTF-16, for the Windows user name, `BBW_` and `TEMP-`.
4. Push, then `gh release create vX.Y.Z <exe> --title "Better Bing Wallpaper X.Y.Z" --notes-file ... --latest`. The asset **must** be named `better-bing-wallpaper.exe`, or every installed copy silently stops updating.
5. Verify through `api.github.com/.../releases/latest`: the tag, the asset name, the `digest`, and that a fresh download's SHA-256 matches.
6. Confirm the installed copy in `%LOCALAPPDATA%\Programs\BetterBingWallpaper` updates: within a day, or at its next start, or quit it from the tray and start it again. It installs only while hidden and idle.

## Open items and ideas

- **Small display bug:** right after changing the cache folder, Settings can show "0 KB used", because the size is measured before the preview is rewritten into the new folder.
- **Install freezes briefly:** `install_update` runs on the UI thread, so a held file can freeze the window up to about 2 s after clicking Update. This was kept on purpose; see the update.rs notes above.
- **Full disk:** a disk that fills up during downloads may still be reported as "Can't reach Bing", because the 5-byte probe write can succeed on a full NTFS volume.
- **The README "Not tested" list is current:**
  - Windows 10;
  - the tray menu entries;
  - real network shares;
  - protected install folders;
  - GPU fallback;
  - non-en-US Bing regions.

## Agent memory

Learnings from the session that built v1.1.0 are saved as Claude Code memory under the project folder for the original wallpapers project (`~\.claude\projects\C--Users-<user>-Pictures-wallpapers\memory\`). They cover tests that must be able to fail, test side effects on Windows, safe source editing, reviewing state and flags, real user scenarios, and the advisor workflow. A session opened in `E:\BetterBingWallpaper` uses a different memory folder, so this file repeats what matters.
