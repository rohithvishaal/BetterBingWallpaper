# Better Bing Wallpaper: Codebase Guide for Rust Engineers

This guide describes v1.2.0 (commit `22ef42c`). Line numbers are written as file:line, for example `update_inner` at main.rs:940, and refer to that version.

## How to read this guide

The whole app is four Rust files, 4,165 lines in total. Almost everything flows through one function: `App::update_inner` in `main.rs`. Learn that function and the `Message` enum it matches on, and the rest falls into place.

The app is the Windows tray app published at [rohithvishaal/BetterBingWallpaper](https://github.com/rohithvishaal/BetterBingWallpaper). This guide assumes you know basic Rust (structs, enums, `match`, `Result`), but not iced or the Win32 API.

Suggested reading order:

1. The big picture and the file map below, to see the four files and who calls whom.
2. `main.rs`: the `Message` enum (main.rs:108), the `App` struct (main.rs:224), then `update_inner` (main.rs:940).
3. The end-to-end flows near the end of this guide. Follow one flow, such as the daily sync, through the code with the line numbers given.
4. `data.rs`, `update.rs` and `sys.rs` as each flow reaches them.

Line numbers drift as the code changes; search for the function name if a number is off. [`HANDOFF.md`](../HANDOFF.md) in the repo root has the build, test and release checklists.

## The big picture

Better Bing Wallpaper is a single-window desktop app that lives in the system tray. It downloads Bing's picture of the day, makes it the desktop wallpaper, and lets you browse every past picture with its place and photographer. You can mark pictures as favourites and export them as a ZIP file. The app also updates itself from GitHub releases.

It is built on [iced](https://iced.rs), a GUI library that uses the Elm architecture. Three ideas drive the whole program:

- **One state struct.** Everything the app knows lives in `App` (main.rs:224): the picture list, favourites, filters, scroll position, flags such as `syncing`, and the update state.
- **Messages, not callbacks.** A click, a finished download or a timer tick each become a `Message` value. iced hands every message to `App::update`, which changes the state and may return a `Task`: async work whose result comes back later as another `Message`.
- **The view is a pure function.** `App::view` builds the screen from the current state every time it changes. It never changes state itself.

Slow work never runs on the UI thread. Network calls, disk scans, image decoding, folder moves and the ZIP export run on worker threads or async tasks, then report back with a message. The diagram below shows the parts and where each one runs.

```mermaid
flowchart TB
    subgraph UI["UI thread: the iced event loop (main.rs)"]
        direction TB
        App["struct App<br/>pictures, favourites, filters,<br/>busy flags, update state"]
        Update["update()<br/>matches the Message,<br/>changes fields, returns a Task"]
        View["view()<br/>draws widgets from the state,<br/>never changes it"]
        Sub["subscription()<br/>tray, ticker, keys,<br/>window events"]
    end
    subgraph BG["Background: async tasks and worker threads"]
        direction TB
        Tasks["Task::perform<br/>scan, set wallpaper, previews,<br/>ZIP export, update check and download"]
        Sync["sync_stream<br/>a thread running data::sync()<br/>with progress messages"]
        Move["move_stream<br/>a thread running data::move_pictures()<br/>with progress"]
        Thumbs["2 thumbnail workers<br/>queue in data.rs, rows on screen<br/>first, decode and cache"]
    end
    subgraph OUT["Outside world: blocking calls through ureq, std::fs and Win32"]
        direction TB
        Bing["www.bing.com<br/>HPImageArchive feed,<br/>4K and 1080p images"]
        GitHub["api.github.com<br/>latest release,<br/>exe and its SHA-256"]
        Disk["Disk<br/>pictures and sidecars, cache,<br/>settings.txt, favourites.txt, ZIP"]
        Windows["Windows<br/>wallpaper, registry,<br/>mutex, show event"]
    end
    UI <-- "starts a Task or thread, gets a Message back" --> BG
    BG -- "blocking calls" --> OUT
```

The UI thread only changes state and starts work. The blocking calls to Bing, GitHub, the disk and Windows happen in the background row, and their results return as messages.

## File map: who owns what

`main.rs` is the only file that knows about the GUI. The other three are plain libraries of functions that `main.rs` calls. `main.rs` declares them with `mod data;`, `mod sys;` and `mod update;` (main.rs:3-5), so each file is a module of the same crate.

| File | Lines | Owns | Uses from the crate | External crates it leans on |
|---|---|---|---|---|
| `src/main.rs` | 2,595 | The iced app: `App` state, `Message`, `update`, `view`, `subscription`, the tray icon, the All/Favourites tabs, the export status bar, background streams | `data`, `sys`, `update` | iced, tray-icon, rfd |
| `src/data.rs` | 1,055 | Files on disk and Bing: scanning pictures, the Bing sync, downloads, thumbnail cache and worker threads, folder moves, `settings.txt`, `favourites.txt`, the ZIP export | `sys::pictures_folder` only | ureq, serde_json, image, zip, iced (futures channels only) |
| `src/update.rs` | 184 | Self-update: ask GitHub for the latest release, download and verify the exe, swap it in | nothing | ureq, serde_json, sha2 |
| `src/sys.rs` | 331 | Win32 glue: set the wallpaper, single-instance mutex, show-window event, Run key, restart, Pictures folder, memory trim, app and heart icons | nothing | windows-sys |

Two rules keep the dependency arrows simple:

- `data`, `update` and `sys` never send a `Message` and never touch `App`. They take plain arguments and return plain values or `Result<_, String>`. Only `main.rs` turns results into messages.
- Arrows only point out of `main.rs`, plus one from `data` to `sys`. Nothing calls back into `main.rs`, so there are no cycles.

```mermaid
flowchart LR
    subgraph MAIN["main.rs (2,595 lines)"]
        direction LR
        M1["fn main()<br/>single instance, renderer"]
        M2["App::new()<br/>startup tasks"]
        M3["update_inner()<br/>one arm per Message"]
        M4["helper methods on App<br/>apply, sync_task, ensure_thumbs"]
        M5["streams<br/>sync, move, tray, ticker threads"]
        M6["view functions<br/>read self only, change nothing"]
    end
    DATA["data.rs (1,055 lines)<br/>scan(), sync()<br/>move_pictures()<br/>cached(), request_thumb()<br/>set_view(), clear_queue()<br/>prune_cache(), cache_size()<br/>check_picture_dir()<br/>check_cache_dir()<br/>setting_str(), set_setting_str()<br/>wall_dir()<br/>load_favourites()<br/>save_favourites()<br/>export_favourites_zip()"]
    SYS["sys.rs (331 lines)<br/>set_wallpaper()<br/>current_wallpaper()<br/>already_running_after_wait()<br/>restart_self(), start_new_copy()<br/>create_show_event()<br/>wait_for_show_request()<br/>ask_running_copy_to_show()<br/>autostart_enabled()<br/>set_autostart()<br/>trim_memory()<br/>icon_rgba(), heart_rgba()"]
    UPD["update.rs (184 lines)<br/>check(), download()<br/>install(), clean_up()<br/>can_self_update()<br/>current_version()"]
    MAIN -- "disk, Bing, cache, favourites" --> DATA
    MAIN -- "Windows calls" --> SYS
    MAIN -- "self-update" --> UPD
    DATA -- "pictures_folder()" --> SYS
```

Each right-hand box lists the main functions `main.rs` calls in that module. The one link that does not start in `main.rs` is `data::default_wall_dir()` calling `sys::pictures_folder()` (data.rs:618).

The other files in the repo: `Cargo.toml` (dependencies and the release profile, which sets `panic = "abort"`), `build.ps1` (release build with the GNU toolchain), `README.md`, `HANDOFF.md`, `docs/` (this guide and the README screenshots), and `sbom/` (the SBOM and VEX for 1.1.0, and the scripts that made them).

## main.rs: the app and its message loop

`main.rs` is long but regular: one state struct, one message enum, one big `match`, and view functions. The table is a map of the file from top to bottom.

| Lines | Block | What it does |
|---|---|---|
| 25-50 | `COLUMNS` and other constants | Layout sizes (`CELL_W`, `ROW_STRIDE`, `SIDEBAR_WIDTH`, `TAB_H`, `EXPORT_BAR_H`), `COLUMNS = 3`, scroll tuning |
| 52-87 | `fn main()` | Single-instance check, `--background` / `--restarted` flags, picks the renderer, starts iced |
| 108-172 | `enum Message` | Every event the app reacts to (56 variants) |
| 175-222 | `enum Tab` and other small enums | `Tab`, `Nav`, `ThumbReply`, `PreviewReply`, `UpdateState`, `Status` |
| 224-314 | `struct App` | All app state |
| 316-369 | `build_tray`, `tray_worker` | Tray icon and menu; turns tray events into messages |
| 372-466 | `App::new` | Initial state and the startup tasks |
| 468-496 | `App::subscription` | Long-running event sources: tray, ticker, keys, window events, animation frames |
| 498-887 | `preview_task` and other helpers on `App` | Preview loading, favourites, filtering, thumbnails, scrolling, update gate, sync start, applying wallpapers |
| 889-938 | `App::update` | Wrapper: runs `update_inner`, then decides whether to force a repaint |
| 940-1736 | `App::update_inner` | The big `match message`: one arm per message |
| 1739-2483 | `view` and the other view functions | `view`, `sidebar`, `grid`, `hero`, `thumb_cell`, `settings_view`, `detail` (plus the `notify` helper) |
| 2485-2595 | `field` and other free functions | `field`, `ticker`, `matches_query`, `sync_stream`, `move_stream`, `same_folder`, `human_bytes` |

### Startup: `main()` and `App::new()`

`main()` runs before any window exists. It asks `sys::already_running_after_wait` whether another copy holds the single-instance mutex. If so, a normal launch calls `sys::ask_running_copy_to_show` and exits, so the running copy opens its window instead. Then it reads the `gpu` setting through `data::load_gpu()`, sets the `ICED_BACKEND` variable, and hands three functions to iced: `App::new`, `App::update` and `App::view`.

`App::new` builds the initial `App`. While doing so it loads the favourites with `data::load_favourites()` (main.rs:429) and draws the two heart icons once with `sys::heart_rgba` (main.rs:434). It then returns a batch of startup tasks:

- resume an interrupted folder move (the `move_from` setting), through `move_stream`;
- delete leftovers of an earlier update with `update::clean_up()` (deliberately synchronous, before the update check starts);
- `data::scan()`, which comes back as `Message::Scanned`;
- `data::prune_cache()`;
- the first update check, `update_check_task()`.

### The state: `struct App`

The fields fall into a few groups. Reading them by group is easier than top to bottom:

| Group | Fields | Notes |
|---|---|---|
| Picture list | `all`, `entries`, `selected`, `current` | `all` is every picture, newest first. `entries` is the filtered subset the grid shows; `selected` indexes into `entries`. `current` is the wallpaper on screen now. |
| Filters | `tab`, `query`, `year`, `month`, `day`, `years`, `months`, `days` | `tab` is All or Favourites. The drop-downs narrow each other and count only the pictures the tab shows (`rebuild_options`, main.rs:560). |
| Favourites and export | `favourites`, `heart_empty`, `heart_filled`, `export_status`, `export_seq` | `favourites` is a set of `YYYY-MM-DD` dates, so a favourite is keyed by date, not by `Entry::key()`. `export_status` is the message in the bar at the bottom of the sidebar; `export_seq` stops an old timer from clearing a newer message. |
| Images | `thumbs`, `loading`, `failed_thumbs`, `preview`, `preview_failed`, `generation` | Thumbnails are keyed by `Entry::key()` (date + file size), never by list position. `generation` discards replies from an older list. |
| Busy flags | `syncing`, `moving`, `applying`, `choosing_folder`, `cache_dialog_open`, `export_dialog_open`, `exporting` | Read together by `busy()` (main.rs:748). `applying` is a counter, because two wallpaper changes can overlap. |
| Self-update | `auto_update`, `update`, `last_update_check` | `update` is an `UpdateState`. See the update.rs section. |
| Window | `visible`, `hidden`, `settings_open`, `win`, `win_w`, `win_h`, `detail_epoch` | `hidden` means started in the tray and never shown yet, so nothing is loaded for display. |
| Scrolling | `scroll`, `scroll_target`, `animating`, `last_frame`, `last_wheel`, `wheel_streak`, `last_first` | Smooth scrolling: `scroll` eases toward `scroll_target` on each `Frame`. |
| Status text | `status`, `notice`, `notice_seq`, `progress`, `folder_problem`, `sync_failed`, `last_sync_ok` | `status` is the line under the preview; `notice` is a short-lived header message. |

### The messages: `enum Message`

Each variant is either a user action or a result coming back from async work. Grouped by where they come from:

| Source | Messages |
|---|---|
| User, in the window | `Select`, `SetWallpaper`, `Refresh`, `Query`, `Year`, `Month`, `Day`, `ClearFilters`, `SelectCurrent`, `SwitchTab`, `ToggleFavourite`, `ExportFavourites`, `DismissExportStatus`, `Wheel`, `Nav`, `OpenSettings`, `CloseSettings`, `ToggleGpu`, `ToggleAutostart`, `ToggleAutoUpdate`, `InstallUpdate`, `ChoosePicturesDir`, `ChooseCacheDir`, `ClearCache` |
| Tray and second launch | `TrayMenu`, `TrayShow` |
| Window events | `WinId`, `CloseRequested`, `Resized`, `Frame` |
| Timers | `AutoSync` (every 10 minutes from `ticker`), `ClearNotice`, `ClearExportStatus` |
| Results of async work | `Scanned`, `Reloaded`, `Synced`, `SyncProgress`, `Thumb`, `PreviewReady`, `WallpaperSet`, `Reapplied`, `UpdateChecked`, `UpdateDownloaded`, `MaybeInstall`, `PicturesDirChosen`, `MoveAnswer`, `FolderRefused`, `MoveProgress`, `MoveDone`, `CacheDirChosen`, `CacheDirChecked`, `CacheCleared`, `CacheSized`, `Trimmed`, `ExportPathChosen`, `ExportDone` |

A useful habit: to learn what a button does, find the `Message` it sends in a view function, then find the matching arm in `update_inner`. For example, the "Set as wallpaper" button in `detail()` sends `Message::SetWallpaper` (main.rs:2467), and its arm is `Message::SetWallpaper` (main.rs:1495).

### The loop: `update` and `update_inner`

`App::update` (main.rs:889) is a thin wrapper. It notes whether the message changes the right-hand pane and what the status was, calls `update_inner`, then bumps `detail_epoch` at most once. `view` uses `detail_epoch % 2` to nudge the pane's background by 1/255, which forces the tiny-skia renderer to repaint the whole pane; otherwise old letters can be left behind. Two bumps in one update would cancel out, which is why there is exactly one.

`update_inner` (main.rs:940) is one `match` with an arm per message. Each arm changes some fields and returns a `Task<Message>`: `Task::none()`, one `Task::perform(async work, Message::Something)`, or several combined with `Task::batch`. Arms are short and call helper methods for anything shared:

- `sync_task()` (main.rs:791) sets `syncing` and starts `sync_stream()`; it refuses while a move or folder choice is under way.
- `apply(i)` (main.rs:825) and `apply_date(date)` (main.rs:882) increment `applying` and call `sys::set_wallpaper` in a task.
- `refilter()` (main.rs:596) rebuilds `entries` from the tab, the search text and the drop-downs, and starts thumbnail and preview jobs.
- `ensure_thumbs()` (main.rs:652) asks for thumbnails up to 3 rows either side of the visible rows and forgets those more than 12 rows away.
- `busy()` (main.rs:748) and `maybe_install()` (main.rs:760) form the update gate: an update installs only when auto-update is on, an update is `Ready`, the window is hidden and nothing is busy. Every arm that ends a busy period calls `maybe_install()`.

```mermaid
flowchart TD
    W["a widget is clicked<br/>button, toggle, text box"] --> M
    S["a subscription fires<br/>tray, ticker, keys, window"] --> M
    F["a Task finishes<br/>result mapped to a Message"] --> M
    M["Message<br/>one enum value, for example Synced"] --> U["App::update()<br/>runs update_inner, then<br/>repaints the pane once"]
    U --> UI["update_inner()<br/>one match arm changes fields<br/>and returns a Task"]
    UI --> V["view()<br/>iced redraws the window<br/>from the new state"]
    UI --> K["Task<br/>runs async or on a thread,<br/>the window stays responsive"]
    V -. "the user acts on it" .-> W
    K -. "later, with the result" .-> F
```

Every event, whatever its source, becomes a `Message` and goes down the middle column. The two outputs loop back: the redrawn window gives the user new widgets to click, and a finished `Task` delivers its result as the next message.

### Long-running sources: `subscription` and streams

`App::subscription` (main.rs:468) lists event sources that run for the life of the app: `tray_worker`, `ticker`, key presses (Page Up, Page Down, Home, End), close requests, resizes, and animation frames (only while `animating`, so an idle app costs nothing).

`tray_worker`, `ticker`, `sync_stream` and `move_stream` share one pattern. Each starts a plain `std::thread`, gives it the sending end of a channel, and wraps the receiving end in an iced `Stream` that yields `Message`s. That is how blocking code (Win32 waits, ureq downloads, file copies) feeds the async GUI without blocking it.

### The view: `view` and its helpers

`view` (main.rs:1739) is a row of two parts: `sidebar()` on the left and `detail()` on the right.

- `sidebar()` (main.rs:1773) holds the header with the sync progress, the All/Favourites tab bar with the "Export ZIP" button, the filters, `hero()` (the orange card for the current wallpaper) and `grid()` of `thumb_cell`s. When `export_status` is set, it draws the export bar at the bottom (main.rs:1981). `bottom_bar_height()` (main.rs:1748) takes that bar's height off the scrollable area.
- `detail()` (main.rs:2355) shows the selected picture's preview, sized 16:9 to the pane's width, with a heart in its corner, and its fields (`field()`, main.rs:2485), or `settings_view()` when Settings is open.
- `heart_button()` (main.rs:540) draws the heart used on each thumbnail and on the preview. It sends `ToggleFavourite`.

View functions only read `&self` and attach `Message`s to widgets.

## data.rs: pictures, Bing, cache, settings and favourites

`data.rs` is everything that touches the disk or Bing. Its functions are blocking and synchronous, so `main.rs` calls the slow ones inside a task or a worker thread, never directly in a view.

### The data types

- `Entry` (data.rs:22) is one picture: its `date` (`YYYY-MM-DD`, from the file name `bing_YYYY-MM-DD.jpg`), `path`, optional `meta`, and `len` (file size). `Entry::key()` (data.rs:1052) returns `date_size`; the app uses this key to identify a picture across reloads.
- `Meta` (data.rs:15) is the title, place and photographer, read from the `.json` sidecar next to each picture. `parse_copyright` (data.rs:41) splits Bing's copyright string into place and photographer.
- `SyncReport` (data.rs:96) is what a sync returns: counts of `downloaded`, `sidecars` written and `failed`, plus `apply` (today's date if it was just downloaded) and `folder` (set when the folder, not the network, is the problem).
- `Progress` (data.rs:133) feeds the progress bar; `MoveReport` (data.rs:704) counts the results of a folder move; `ExportReport` (data.rs:965) says how many favourites were exported and how many files were missing.

### Scanning and syncing

`scan()` (data.rs:67) lists `bing_*.jpg` in the picture folder, reads each sidecar, and returns entries newest first. It is cheap and is called after every change.

`sync()` (data.rs:221) keeps the folder in step with Bing's feed. In order:

1. Create the folder if needed; remove stale `.part` files (`clean_stale_parts`).
2. Fetch the feed with `idx=0` (`feed()`, data.rs:112). If every day in it already has a picture and a sidecar, return at once. This is the common case and costs one small request.
3. Probe the folder with `check_picture_dir` before downloading, so a read-only folder or missing drive is reported as such.
4. Fetch `idx=7` as well; the two calls cover the 15 days Bing serves.
5. For each day: write a missing sidecar, or match an old picture by its exact 4K byte size, or download the picture (4K first, then 1920x1080).
6. If any download failed, probe the folder again to tell a folder problem from a network one.

`download()` (data.rs:158) writes to `bing_<date>.jpg.<pid>.part` and renames it into place only when complete. It rejects empty bodies and bodies shorter than their `Content-Length`, so a cut connection never leaves a broken picture behind.

### Thumbnails and previews

`cached(path, kind)` (data.rs:341) returns a small copy of a picture, making it on first use: a 256x144 PNG thumbnail with rounded corners baked in, or a 1600x900 JPEG preview. The file name includes the size, so a replaced picture never shows a stale copy.

Thumbnails come from a priority queue served by two worker threads (from `VIEW` to `request_thumb`, data.rs:454-563). `main.rs` calls `set_view(first, count, down)` whenever the grid scrolls, and `request_thumb(path, row, pinned)` returns a future. Each free worker picks the most useful job by `score()`: pinned pictures first, then rows on screen, then rows ahead in the scroll direction. Jobs more than 6 rows away are answered `Dropped` without being run. `clear_queue()` drops everything when the list changes.

`prune_cache()` (data.rs:418) keeps the 200 newest previews and deletes old temp files. `is_cache_file()` (data.rs:654) is strict, so a user-chosen cache folder never loses files the app did not make.

### Folders and moves

`wall_dir()` (data.rs:622) and `cache_dir()` (data.rs:635) return the chosen folder from settings, or the default. `check_picture_dir` and `check_cache_dir` write and delete a small probe file to prove a folder is usable. `move_pictures()` (data.rs:776) moves each picture and its sidecar with `move_file()`: a rename on the same drive, otherwise copy to `.part`, rename, then delete the original.

### Settings and favourites

Settings are `key=value` lines in `%LOCALAPPDATA%\bing-wall\settings.txt`. `setting_str` (data.rs:861) and `set_setting_str` (data.rs:872) read and write one key; `setting` and `set_setting` wrap them for yes/no values. Every read and write holds `SETTINGS_LOCK` (data.rs:854), because a write rewrites the whole file and background threads read it too.

Writes go through `write_atomic()` (data.rs:910): write a temp file next to the real one, flush it with `sync_all`, then rename it over the old file with `rename_retry` (5 tries, 50 ms apart). A crash therefore leaves the old file or the new one, never half of one. If the rename keeps failing, for example because another program holds the file open, it falls back to a plain write rather than lose the setting.

| Key | Meaning | Default |
|---|---|---|
| `gpu` | Use the wgpu renderer instead of tiny-skia | off |
| `autoupdate` | Self-update from GitHub | on |
| `pictures_dir` | Picture folder | `Pictures\wallpapers` |
| `cache_dir` | Thumbnail and preview cache | `%LOCALAPPDATA%\bing-wall\cache` |
| `move_from` | Old folder of a move that has not finished | unset |
| `last_applied` | Newest picture date known to be applied, for the missed-wallpaper catch-up | unset |

Favourites live in their own file, `%LOCALAPPDATA%\bing-wall\favourites.txt`: one `YYYY-MM-DD` date per line, sorted. `load_favourites()` (data.rs:943) skips any line that is not a date. `save_favourites()` (data.rs:956) writes the whole set through `write_atomic` while holding `FAVOURITES_LOCK` (data.rs:936).

### The ZIP export

`export_favourites_zip(files, dest)` (data.rs:972) writes the given pictures into a ZIP with the `zip` crate, using `Stored` compression: the JPEGs are already compressed, so they are copied in as they are. Like a download, it writes to a `.part` temp file, flushes it with `sync_all`, then renames it to the chosen name. A picture file that has gone missing is counted in `missing` and skipped. If none of the files exist, the export fails and the temp file is deleted.

### Who calls data.rs

The right column says where the call runs, which matters because these functions block.

| data.rs function | Called from (main.rs line) | Runs on |
|---|---|---|
| `scan()` | `App::new` main.rs:461, `MoveAnswer` main.rs:1190, `MoveDone` main.rs:1315, `Synced` main.rs:1425, `Refresh` main.rs:1577 | a Task |
| `sync()` | `sync_stream` main.rs:2555 | the sync thread |
| `move_pictures()` | `move_stream` main.rs:2571 | the move thread |
| `cached(path, Kind::Preview)` | `preview_task` main.rs:514 | a Task |
| `request_thumb()` | `ensure_thumbs` main.rs:703 | the 2 thumbnail workers |
| `set_view()`, `clear_queue()` | `ensure_thumbs` main.rs:661, `refilter` main.rs:630 | UI thread (they only update the queue) |
| `prune_cache()` | `App::new` main.rs:462 | a Task |
| `check_picture_dir()`, `count_pictures()` | `PicturesDirChosen` main.rs:1144, main.rs:1147 | a Task |
| `check_cache_dir()` | `CacheDirChosen` main.rs:1344 | a Task |
| `cache_size()`, `clear_cache()` | `OpenSettings` main.rs:1102, `CacheDirChecked` main.rs:1365-1366, `ClearCache` main.rs:1373 | a Task |
| `load_favourites()` | `App::new` main.rs:429 | UI thread (one small local file) |
| `save_favourites()` | `ToggleFavourite` main.rs:1621 | UI thread (one small local file) |
| `export_favourites_zip()` | `ExportPathChosen` main.rs:1686 | a Task |
| `setting_str()`, `set_setting_str()`, `set_wall_dir()`, `set_cache_dir()` | `App::new`, `MoveAnswer`, `MoveDone`, `CacheDirChecked`, `note_applied`, `apply_missed` and others | UI thread (one small local file) |

## update.rs: the self-updater

`update.rs` replaces the running exe with a newer release, but only after checking it against the SHA-256 that GitHub publishes. The file is 184 lines and has four public steps; `main.rs` decides when each one runs.

| Function | Line | What it does | Called from main.rs |
|---|---|---|---|
| `check()` | update.rs:67 | Asks the GitHub `releases/latest` API. Returns `Ok(None)` when up to date. Requires an asset named exactly `better-bing-wallpaper.exe`, a download URL starting with `https://github.com/`, and a `sha256:` digest. | `update_check_task()`, main.rs:743 |
| `download(&release)` | update.rs:115 | Streams the exe to `<exe>.new`, hashing as it writes, then checks the hash and size. Deletes the file on any mismatch. | `UpdateChecked` arm, main.rs:1045 |
| `install(&new)` | update.rs:151 | Renames the running exe to `.old` and `.new` into its place. Windows allows renaming a running program but not overwriting it. Puts the old exe back if the second rename fails. | `install_update()`, main.rs:773 |
| `clean_up()` | update.rs:180 | Deletes `.old` and `.new` left by an earlier run. | `App::new`, main.rs:455 |

Helpers: `is_newer()` compares `major.minor.patch`; `can_self_update()` returns false for an exe inside `target\release` or `target\debug`, so a developer build is never replaced; `rename_with_retry()` retries for about 2 seconds because antivirus scanners briefly hold new exe files.

In `main.rs`, the field `update: UpdateState` tracks where the process is. The rules that keep it safe:

- Only one check or download runs at a time: `update_check_task()` starts only from `Idle`.
- Every failure returns to `Idle`. A failed check also clears `last_update_check`, so the next 10-minute tick tries again.
- Turning auto-update off throws away a `Ready` file, and results that arrive while it is off are discarded.
- Installing exits the app, so it waits for `maybe_install()`: window hidden and `busy()` false. While the window is open, the user can click Update instead. `install_update()` calls `update::install()` directly on the UI thread, on purpose: as a background task, a sync or wallpaper change could start between the busy check and the exit. The cost is that a file held by antivirus can freeze the window for up to about 2 seconds.
- After `install()`, `sys::start_new_copy` starts the new exe with `--restarted` (and `--background` if hidden), and this copy exits through `iced::exit()`. The new copy waits up to 30 seconds for the old one to release the single-instance mutex.

```mermaid
stateDiagram-v2
    [*] --> Idle
    Idle --> Checking : startup or daily tick, auto-update on
    Checking --> Downloading : newer release, auto-update on
    Checking --> Idle : up to date, turned off, or error
    Downloading --> Ready : SHA-256 and size match
    Downloading --> Idle : download failed or turned off
    Ready --> Idle : turned off, or install failed
    Ready --> [*] : install_update() when hidden and not busy, or Update clicked
```

`UpdateState` has four values: `Idle`, `Checking`, `Downloading` and `Ready`. The only way out of the diagram is from `Ready`, through `install_update()`, which ends this process and starts the new exe. Each state's arm in `update_inner` handles both its forward and its return arrow: `UpdateChecked` (main.rs:1040), `UpdateDownloaded` (main.rs:1061) and `ToggleAutoUpdate` (main.rs:1018).

## sys.rs: talking to Windows

`sys.rs` wraps every Win32 call the app makes, so almost all `unsafe` code lives in one file (the only other `unsafe` block is `std::env::set_var` in `main()`, main.rs:70). Each function converts Rust strings to UTF-16 with `wide()` (sys.rs:17), makes the call through the `windows-sys` crate, and returns a plain Rust value.

| Function | Line | Windows API | Used for | Called from (main.rs line) |
|---|---|---|---|---|
| `set_wallpaper(path)` | sys.rs:36 | `SystemParametersInfoW(SPI_SETDESKWALLPAPER)`, plus registry values for the Fill style | Every wallpaper change | `apply` main.rs:830, `apply_date` main.rs:886, `MoveDone` main.rs:1306, each inside a Task |
| `current_wallpaper()` | sys.rs:176 | Reads `WallPaper` under `HKCU\Control Panel\Desktop` | Finding the current picture; re-pointing it after a folder move | `MoveDone` main.rs:1301, `find_current` main.rs:1767 |
| `already_running()` | sys.rs:61 | Named mutex `Local\BingWallGuiSingleInstance` | One copy at a time | `already_running_after_wait` in sys.rs |
| `already_running_after_wait(wait)` | sys.rs:211 | Same, retried up to 300 times at 100 ms | A restarted copy waits for the old one to exit | `main()` main.rs:56 |
| `create_show_event`, `wait_for_show_request`, `ask_running_copy_to_show` | sys.rs:230-258 | Named event `Local\BingWallGuiShow` | A second launch opens the running copy's window | `create_show_event` main.rs:64; `wait_for_show_request` in `tray_worker` main.rs:358; `ask_running_copy_to_show` main.rs:59 |
| `autostart_enabled`, `set_autostart(on)` | sys.rs:265, sys.rs:283 | Run key value `BingWallpapers` under HKCU | "Start with Windows" | `autostart_enabled` in `App::new` main.rs:388; `set_autostart` in `ToggleAutostart` main.rs:1383 |
| `restart_self()`, `start_new_copy(exe, background)` | sys.rs:201, sys.rs:305 | `std::process::Command` | Switching renderer; starting the updated exe | `restart_self` in `ToggleGpu` main.rs:1558; `start_new_copy` in `install_update` main.rs:775 |
| `pictures_folder()` | sys.rs:315 | `SHGetKnownFolderPath(FOLDERID_Pictures)` | Default picture folder (follows OneDrive redirection) | `data::default_wall_dir`, data.rs:618 |
| `trim_memory()` | sys.rs:52 | `K32EmptyWorkingSet` | Gives memory back while the app sits in the tray | `CloseRequested` main.rs:1593, in a Task |
| `icon_rgba(n)` | sys.rs:80 | none, draws pixels | The window and tray icon (a sun over two mountains) | `main()` main.rs:81, `build_tray` main.rs:327 |
| `heart_rgba(n, filled)` | sys.rs:126 | none, draws pixels | The empty and filled heart for favourites | `App::new` main.rs:434-435 |

The show-window event is how a second launch reaches the first copy. `tray_worker` in `main.rs` runs a thread that blocks in `wait_for_show_request()`. A second launch finds the mutex taken, calls `ask_running_copy_to_show()` to signal the event, and exits. The waiting thread wakes and sends `Message::TrayShow`.

## End-to-end flows

These walk-throughs follow one feature from its trigger to its final message, with the line in `main.rs` for each arm. Read them with the code open; they are the fastest way to see how the files link up at run time.

### Startup at sign-in

1. Windows runs the exe with `--background` from the Run key. `main()` (main.rs:52) calls `sys::already_running_after_wait(false)`; no other copy holds the mutex, so it continues.
2. `main()` calls `sys::create_show_event()`, reads `data::load_gpu()` to pick the renderer, and starts iced with the window hidden.
3. `App::new()` (main.rs:372) reads the settings and favourites, builds the tray icon, resumes any unfinished folder move, runs `update::clean_up()`, and starts a batch: `data::scan()`, `data::prune_cache()`, the window id and `update_check_task()`.
4. `Message::Scanned` (main.rs:996) loads the list. Thumbnails are skipped while `hidden`. On the first scan only, `apply_missed()` sets a picture that was downloaded but never applied. Then `sync_task()` starts the daily sync below.
5. Later, a click on the tray icon sends `TrayShow`. `show_window()` (main.rs:801) clears `hidden`, loads thumbnails and the preview for the first time, and starts another sync.

### Daily sync and the new wallpaper

This is the flow that touches every file. The diagram shows who talks to whom, top to bottom in time.

```mermaid
sequenceDiagram
    participant T as ticker thread
    participant UI as UI thread, update_inner()
    participant S as sync thread, data::sync()
    participant B as Bing and disk
    participant W as Windows, sys.rs
    T->>UI: AutoSync, every 10 min
    UI->>S: sync_task() starts sync_stream
    S->>B: feed, idx=0 and idx=7
    S->>B: download missing days
    loop while downloading
        S-->>UI: SyncProgress
    end
    S-->>UI: Synced(SyncReport)
    UI->>B: data::scan() in a Task
    B-->>UI: Reloaded(entries)
    UI->>W: apply_date() runs sys::set_wallpaper in a Task
    W-->>UI: WallpaperSet(Ok(date))
    UI->>UI: note_applied(), then maybe_install()
```

The UI thread never waits: it starts work, returns, and picks up each result as a separate message. The numbered steps below walk through the same arrows with line numbers.

1. The `ticker` thread (main.rs:2503) sends `AutoSync` every 10 minutes. The `Message::AutoSync` arm (main.rs:1005) starts a sync if the last good one is over 2 hours old or the last one failed.
2. `sync_task()` sets `syncing = true` and runs `sync_stream()`, which calls `data::sync()` on its own thread and forwards each `Progress` as `SyncProgress`.
3. `data::sync()` checks Bing's feed, downloads missing days, and returns a `SyncReport`, sent as `Synced`.
4. `Message::Synced` (main.rs:1402) clears `syncing`, shows any folder problem, stores `r.apply` in `pending_apply`, and starts `data::scan()`, which returns as `Reloaded`.
5. `Message::Reloaded` (main.rs:1390) loads the new list and calls `apply_date()`: `applying` goes up by one and `sys::set_wallpaper` runs in a task.
6. `Message::WallpaperSet` (main.rs:1499) lowers `applying`, records the date with `note_applied()`, shows "Wallpaper set to...", and calls `maybe_install()` in case an update was waiting.

### Changing the picture folder

1. "Change..." in Settings sends `ChoosePicturesDir`. The `Message::ChoosePicturesDir` arm (main.rs:1112) does nothing while an export is under way. Otherwise it sets `choosing_folder` (which blocks syncs) and opens the rfd folder picker in a task.
2. `Message::PicturesDirChosen(Some(new))` (main.rs:1134) runs a task that probes the new folder with `data::check_picture_dir`, counts pictures with `data::count_pictures`, and asks Yes / No / Cancel. The answer comes back as `MoveAnswer`, or `FolderRefused` if the folder is unusable.
3. Yes, `Message::MoveAnswer(new, Some(true), count)` (main.rs:1192): saves the new folder and a `move_from` note, sets `moving`, and runs `move_stream()`, which calls `data::move_pictures()` and streams `MoveProgress`. No: switch folders and rescan. Cancel: nothing changes.
4. `Message::MoveDone` (main.rs:1208) clears the note, reports any pictures that could not be moved, re-points the wallpaper if it was one of the moved files (`sys::current_wallpaper`, then `sys::set_wallpaper`, answered by `Reapplied`), rescans, and starts a sync that the move held back.

### Favourites and the ZIP export

1. A heart on a thumbnail or on the preview, drawn by `heart_button()`, sends `ToggleFavourite(date)`. The `Message::ToggleFavourite` arm (main.rs:1617) adds or removes the date and saves the set with `data::save_favourites()` on the UI thread. On the Favourites tab it also calls `refilter()`. If the removed favourite was the selected picture, the next one is selected (or the previous one, at the end of the list); otherwise the selection stays.
2. The tab bar sends `SwitchTab`. The `Message::SwitchTab` arm (main.rs:1609) calls `refilter()`, which shows only favourites on the Favourites tab.
3. On the Favourites tab, "Export ZIP" sends `ExportFavourites`. The button is disabled while an export or a picture move runs. The `Message::ExportFavourites` arm (main.rs:1645) sets `export_dialog_open`, which counts as busy, and opens the rfd save dialog in a task.
4. `Message::ExportPathChosen(Some(mut dest))` (main.rs:1669) adds `.zip` if the name has no extension, collects the favourite pictures' paths, sets `exporting`, and runs `data::export_favourites_zip()` in a task. A cancelled dialog arrives as `ExportPathChosen(None)`, which clears the flag and calls `maybe_install()`.
5. `Message::ExportDone` (main.rs:1690) clears `exporting`, puts the result in `export_status`, and calls `maybe_install()`. A success message is cleared after 10 seconds by `ClearExportStatus(seq)`; the "x" on the bar sends `DismissExportStatus` to clear it at once.

### Self-update

See the update.rs section and its state diagram. The trigger is `update_check_task()` from `App::new` or the daily check in `AutoSync`; the end is `install_update()` (main.rs:770), which calls `update::install`, `sys::start_new_copy` and `iced::exit()`.

## Rust concepts you will meet here

Each row names a concept, says in a line what it means, and points at a place in the code that uses it.

| Concept | In one line | Where to look |
|---|---|---|
| Enums with data | A variant can carry values, so one type can describe many events | `Message` (main.rs:108); `Ready(String, PathBuf)` in `UpdateState` (main.rs:214) |
| Exhaustive `match` | The compiler makes you handle every variant | `update_inner` (main.rs:940) |
| Match guards | `Ok(x) if condition =>` adds a condition to a pattern | `Ok(Some(release)) if self.auto_update` in the `UpdateChecked` arm (main.rs:1041) |
| `let ... else` | Bind a pattern or leave the function early | `let Some(e) = self.entries.get(i) else { return Task::none() };` in `apply` (main.rs:826) |
| `Option` combinators | Chain steps that may be missing without nested `if`s | `self.selected.and_then(...).map(Entry::key)` in `selected_key` (main.rs:524) |
| `Result<_, String>` and `?` | Errors are plain messages; `?` returns early on an error | `data::feed` (data.rs:112), `update::check` (update.rs:67) |
| Closure returning `Result` | `(\|\| { ... })()` lets `?` work inside, with cleanup after it | `download` (data.rs:158), `update::download` (update.rs:115), `export_favourites_zip` (data.rs:972) |
| `std::mem::replace` | Take a value out of a field while leaving a new one in its place | `ToggleAutoUpdate` (main.rs:1033); `show_window` (main.rs:807) |
| `static` with `Mutex` / `Condvar` | Shared state between threads, created without allocation | `QUEUE` (data.rs:476), `SETTINGS_LOCK` (data.rs:854), `FAVOURITES_LOCK` (data.rs:936) |
| Atomics | Lock-free counters and flags shared between threads | `VIEW` (data.rs:454), `DOWN` (data.rs:456); `LATEST` in `preview_task` (main.rs:507) |
| `OnceLock` | Run setup exactly once, lazily | `WORKERS` starts the 2 thumbnail threads (data.rs:477, data.rs:553) |
| Poisoned locks | `lock().unwrap_or_else(\|e\| e.into_inner())` keeps going after a panic elsewhere | `settings_lock` (data.rs:857) |
| Threads + channels | A blocking thread sends results through a channel to async code | `sync_stream` (main.rs:2551), `tray_worker` (main.rs:333) |
| `async move` + futures | Work handed to iced's executor; `oneshot` carries one reply | `request_thumb` (data.rs:552) |
| Labeled blocks | `'item: { ... break 'item; }` leaves a block early without a function | `'item: {` in `sync` (data.rs:279) |
| `let` chains | `if let Some(len) = length && got != len` (edition 2024) | `if let Some(len) = length` in `download` (data.rs:196) |
| `unsafe` + FFI | Calling C functions of Windows; pointers to UTF-16 buffers | every function in `sys.rs` |
| Lifetimes in views | `Element<'a, Message>` borrows the data it shows for as long as the widget lives | `thumb_cell` (main.rs:2156) borrows `&'a self`; `field` (main.rs:2485) borrows `label: &'a str` |

## Making changes

Most changes follow the same recipe: add a `Message` variant, send it from a view or a task, handle it in `update_inner`, and put any disk, network or Windows work in `data.rs`, `update.rs` or `sys.rs`.

| I want to... | Start here |
|---|---|
| Add a button or setting | A widget in `settings_view()` or `detail()` that sends a new `Message`; its arm in `update_inner`; a key in `settings.txt` through `data::setting` / `set_setting` |
| Change what a sync downloads | `data::sync()` and `data::download()` |
| Show more picture details | `Meta` and `read_meta()` in data.rs, then `detail()` and `field()` in main.rs |
| Change the grid or thumbnails | `grid()`, `thumb_cell()`, `ensure_thumbs()` in main.rs; `cached()` and the queue in data.rs; the layout constants at the top of main.rs |
| Change favourites or the export | The `ToggleFavourite`, `SwitchTab`, `ExportFavourites`, `ExportPathChosen` and `ExportDone` arms; `heart_button()` and the tab bar in `sidebar()`; `save_favourites()` and `export_favourites_zip()` in data.rs |
| Change how often it syncs | `ticker()` (10-minute tick) and the `AutoSync` arm (2-hour rule, daily update check) |
| Call a new Windows API | A function in `sys.rs`, plus the matching `windows-sys` feature in `Cargo.toml` |

### Rules that are easy to break

- **Keep slow work off the UI thread.** Network calls, folder scans, image work, the ZIP export and anything that may wait on the picture folder (it can be a disconnected network share) go in `Task::perform(async { ... })` or a worker thread; that is why `MoveDone` gets `old_there` from the move thread. Quick local calls do run inline: settings and favourites reads and writes, registry calls such as `sys::current_wallpaper()`, and one `exists()` on the new folder in `MoveDone`. `install_update()` runs on the UI thread on purpose; see the update.rs section before changing it.
- **Every busy flag needs an exit.** If you add something that must not be interrupted by an update, add it to `busy()` and call `maybe_install()` on every path that ends it, including errors and cancel. The export does this for `export_dialog_open` and `exporting`.
- **Identify pictures by `Entry::key()`, not by index.** Indices change whenever the list is filtered or reloaded; a late reply would land on the wrong picture. Favourites are the one exception: they are stored by date, so a favourite stays one if its file is replaced or moved.
- **Bump `detail_epoch` at most once per update.** Two bumps cancel the repaint. The wrapper `update()` already does it; list new pane-changing messages there.
- **Write files through a temp name, then rename.** Downloads, cache files, settings, favourites and the ZIP export all do this, so a crash never leaves a half-written file under the real name. (Settings and favourites fall back to a plain write if the rename keeps failing; see `write_atomic`.)

### Build and test

Build with `.\build.ps1` (Rust GNU toolchain and WinLibs MinGW, no Visual Studio). It produces `target\release\better-bing-wallpaper.exe`; stop a running copy from that folder first. A build inside `target` never self-updates. There is no permanent test suite; [`HANDOFF.md`](../HANDOFF.md) describes the temporary unit tests and UI test setup that worked, including how to avoid changing your real wallpaper while testing.
