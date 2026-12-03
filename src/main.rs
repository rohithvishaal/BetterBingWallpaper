#![windows_subsystem = "windows"]

mod data;
mod sys;
mod update;

use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
};

use data::{Entry, Kind, pretty_date};
use iced::{
    Alignment, Background, Border, Color, ContentFit, Element, Length, Size, Subscription, Task, Theme,
    futures::{SinkExt, StreamExt},
    mouse,
    widget::{button, column, container, image, mouse_area, pick_list, pin, progress_bar, row, scrollable, space, stack, text, text_input, toggler},
    window,
};
use tray_icon::{
    Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent,
    menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem},
};

const COLUMNS: usize = 3;
const ALL_YEARS: &str = "All years";
const ALL_MONTHS: &str = "All months";
const ALL_DAYS: &str = "All days";
const SIDEBAR_WIDTH: f32 = 440.0;

// Fixed geometry: row positions are deterministic, which is what lets us scroll smoothly and
// build only the visible rows.
const ORANGE: Color = Color::from_rgb(0.976, 0.451, 0.086);
const HEADER_H: f32 = 72.0;
const TAB_H: f32 = 38.0;
const EXPORT_BAR_H: f32 = 62.0;
const HERO_H: f32 = 112.0;
const HERO_GAP: f32 = 12.0;
const FILTER_H: f32 = 96.0;
const SIDEBAR_TOP: f32 = HEADER_H + TAB_H + FILTER_H + HERO_H + HERO_GAP;
const CELL_W: f32 = 127.0;
const CELL_H: f32 = 98.0;
const GAP: f32 = 10.0;
const ROW_STRIDE: f32 = CELL_H + GAP;
const GRID_PAD_X: f32 = 14.0;
const GRID_PAD_Y: f32 = 4.0;
const SCROLLBAR_W: f32 = 10.0;
/// Pixels per wheel notch, and the time constant of the easing (smaller = snappier).
const WHEEL_STEP: f32 = 96.0;
const SCROLL_TAU: f32 = 0.075;

fn main() -> iced::Result {
    let restarted = std::env::args().any(|a| a == "--restarted");
    // Started at logon: live in the tray and keep the window closed until asked for.
    let background = std::env::args().any(|a| a == "--background");
    if sys::already_running_after_wait(restarted) {
        // A normal second launch means "open it": ask the running copy to show its window.
        if !restarted {
            sys::ask_running_copy_to_show();
        }
        return Ok(());
    }

    sys::create_show_event();

    // The renderer is chosen once at startup. "wgpu,tiny-skia" falls back to the CPU renderer
    // when no usable GPU is found.
    let backend = if data::load_gpu() { "wgpu,tiny-skia" } else { "tiny-skia" };
    // SAFETY: nothing else is running yet, so no other thread can be reading the environment.
    unsafe { std::env::set_var("ICED_BACKEND", backend) };

    iced::application(App::new, App::update, App::view)
        .title("Better Bing Wallpaper")
        .theme(|_: &App| theme())
        .subscription(App::subscription)
        .exit_on_close_request(false)
        .window(window::Settings {
            size: Size::new(1180.0, 720.0),
            min_size: Some(Size::new(940.0, 580.0)),
            position: window::Position::Centered,
            icon: window::icon::from_rgba(sys::icon_rgba(64), 64, 64).ok(),
            exit_on_close_request: false,
            visible: !background,
            ..Default::default()
        })
        .run()
}

fn theme() -> Theme {
    Theme::custom(
        "Bing".to_string(),
        iced::theme::Palette {
            background: Color::from_rgb8(0x14, 0x16, 0x1b),
            text: Color::from_rgb8(0xe8, 0xea, 0xee),
            primary: Color::from_rgb8(0x3b, 0x82, 0xf6),
            success: Color::from_rgb8(0x34, 0xd3, 0x99),
            warning: Color::from_rgb8(0xfb, 0xbf, 0x24),
            danger: Color::from_rgb8(0xf8, 0x71, 0x71),
        },
    )
}

fn muted() -> Color {
    Color::from_rgba(1.0, 1.0, 1.0, 0.55)
}

#[derive(Debug, Clone)]
enum Message {
    WinId(Option<window::Id>),
    Scanned(Vec<Entry>),
    Reloaded(Vec<Entry>),
    Synced(Result<data::SyncReport, String>),
    SyncProgress(data::Progress),
    ClearNotice(u64),
    Thumb(u64, String, ThumbReply),
    PreviewReady(String, PreviewReply),
    Select(usize),
    SetWallpaper,
    WallpaperSet(Result<String, String>),
    Refresh,
    ToggleGpu(bool),
    ToggleAutostart(bool),
    ToggleAutoUpdate(bool),
    UpdateChecked(Result<Option<update::Release>, String>),
    UpdateDownloaded(Result<(String, PathBuf), String>),
    InstallUpdate,
    /// Install a downloaded update if the app is idle and the window is closed.
    MaybeInstall,
    /// The wallpaper was pointed at a moved picture's new place.
    Reapplied,
    OpenSettings,
    CloseSettings,
    ChoosePicturesDir,
    PicturesDirChosen(Option<PathBuf>),
    /// Answer to "move the existing pictures?": Some(true) move, Some(false) leave them, None
    /// cancel; with the number of pictures in the old folder.
    MoveAnswer(PathBuf, Option<bool>, usize),
    /// The chosen picture folder cannot be used; the reason.
    FolderRefused(String),
    MoveProgress(usize, usize),
    /// (old folder, new folder, whether the old folder is still there, result)
    MoveDone(PathBuf, PathBuf, bool, Result<data::MoveReport, String>),
    ChooseCacheDir,
    CacheDirChosen(Option<PathBuf>),
    /// The chosen cache folder was test-written (off the UI thread): can it be used?
    CacheDirChecked(PathBuf, Result<(), String>),
    ClearCache,
    CacheCleared(u64),
    CacheSized(u64),
    CloseRequested(window::Id),
    TrayMenu(String),
    TrayShow,
    Trimmed,
    Nav(Nav),
    Query(String),
    Year(String),
    Month(String),
    Day(String),
    ClearFilters,
    SelectCurrent,
    Wheel(mouse::ScrollDelta),
    Frame,
    AutoSync,
    Resized(Size),
    SwitchTab(Tab),
    ToggleFavourite(String),
    ExportFavourites,
    ExportPathChosen(Option<PathBuf>),
    ExportDone(Result<data::ExportReport, String>),
    ClearExportStatus(u64),
    DismissExportStatus,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tab {
    All,
    Favourites,
}

#[derive(Debug, Clone, Copy)]
enum Nav {
    PageUp,
    PageDown,
    Home,
    End,
}

/// A thumbnail job's result, as the UI sees it.
#[derive(Debug, Clone)]
enum ThumbReply {
    Ready(image::Handle),
    /// Not attempted (scrolled away or the list changed); it will be asked for again when needed.
    Dropped,
    /// The picture could not be read; not asked for again until the list reloads.
    Failed,
}

/// A preview job's result.
#[derive(Debug, Clone)]
enum PreviewReply {
    /// The preview's JPEG bytes, read off the UI thread (the cache folder may be a network share).
    Ready(Vec<u8>),
    /// A newer preview was asked for before this one started.
    Skipped,
    Failed,
}

enum UpdateState {
    Idle,
    /// Asking GitHub for the latest release. Only one check or download runs at a time.
    Checking,
    Downloading,
    /// A verified new exe is waiting next to the running one: (version, path).
    Ready(String, PathBuf),
}

#[derive(Clone, PartialEq)]
enum Status {
    Idle,
    Ok(String),
    Err(String),
}

struct App {
    /// Every picture in the folder, newest first.
    all: Vec<Entry>,
    /// The pictures that pass the current filters; the grid and `selected` index into this.
    entries: Vec<Entry>,
    query: String,
    /// `None` = all years.
    year: Option<String>,
    /// Choices for the year filter, starting with "All years".
    years: Vec<String>,
    /// Month (1-12) and day-of-month filters. Each works on its own, across all years, and the
    /// three drop-downs narrow each other: they only offer values that still have pictures.
    month: Option<u32>,
    day: Option<u32>,
    months: Vec<String>,
    days: Vec<String>,
    thumbs: HashMap<String, image::Handle>,
    selected: Option<usize>,
    preview: Option<(String, image::Handle)>,
    pending_apply: Option<String>,
    /// Bumped whenever the list changes, so replies to thumbnail jobs from an older list are ignored.
    generation: u64,
    autostart: bool,
    /// Self-update from GitHub releases (setting "autoupdate", on by default).
    auto_update: bool,
    update: UpdateState,
    last_update_check: Option<std::time::SystemTime>,
    /// Whether the window is on screen (false while it sits in the tray).
    visible: bool,
    settings_open: bool,
    /// Changes whenever the right-hand pane's content changes; see `update`.
    detail_epoch: u64,
    pictures_dir: PathBuf,
    cache_dir: PathBuf,
    cache_bytes: Option<u64>,
    /// (done, total) while pictures are being moved to a new folder.
    moving: Option<(usize, usize)>,
    /// True from "Change..." on the picture folder until the choice is made or cancelled. No sync
    /// starts meanwhile, so nothing is downloaded into a folder that is about to be moved.
    choosing_folder: bool,
    /// Wallpaper changes under way (an update must not exit in the middle of one). A count, since
    /// the startup catch-up and a fresh download can each start one at nearly the same time.
    applying: u32,
    /// False until the first scan after startup, which applies a newest picture that was
    /// downloaded but never applied (the app closed in between).
    startup_scanned: bool,
    /// True from "Change..." on the cache folder until the new folder is chosen and checked, or the
    /// picker is cancelled (an update must not close the picker or exit mid-change).
    cache_dialog_open: bool,
    /// Started hidden in the tray: nothing is loaded for display until the window is first opened.
    hidden: bool,
    last_sync_ok: Option<std::time::SystemTime>,
    sync_failed: bool,
    /// Why the last sync could not save pictures, when the folder (not the network) was at fault.
    folder_problem: Option<String>,
    loading: std::collections::HashSet<String>,
    /// Pictures whose thumbnail could not be made (missing or damaged file). Not retried until the
    /// list is reloaded or filtered again, so a broken file cannot keep the workers busy.
    failed_thumbs: std::collections::HashSet<String>,
    /// Key of the selected picture when its preview could not be made.
    preview_failed: Option<String>,
    last_first: usize,
    last_wheel: Option<std::time::Instant>,
    wheel_streak: u32,
    status: Status,
    syncing: bool,
    /// Download progress while a sync is fetching pictures.
    progress: Option<data::Progress>,
    /// A short message about the last sync, shown in the sidebar header for a few seconds.
    notice: Option<String>,
    notice_seq: u64,
    /// The picture that is the desktop wallpaper right now (may be filtered out of the grid).
    current: Option<Entry>,
    scroll: f32,
    scroll_target: f32,
    animating: bool,
    last_frame: Option<std::time::Instant>,
    win_w: f32,
    win_h: f32,
    gpu: bool,
    win: Option<window::Id>,
    _tray: Option<TrayIcon>,
    tab: Tab,
    favourites: HashSet<String>,
    export_dialog_open: bool,
    exporting: bool,
    export_status: Option<(bool, String)>,
    export_seq: u64,
    heart_empty: image::Handle,
    heart_filled: image::Handle,
}

fn build_tray() -> Option<TrayIcon> {
    let menu = Menu::new();
    let open = MenuItem::with_id("open", "Open Better Bing Wallpaper", true, None);
    let latest = MenuItem::with_id("latest", "Set latest as wallpaper", true, None);
    let quit = MenuItem::with_id("quit", "Quit", true, None);
    menu.append_items(&[&open, &latest, &PredefinedMenuItem::separator(), &quit]).ok()?;

    TrayIconBuilder::new()
        .with_menu(Box::new(menu))
        .with_menu_on_left_click(false)
        .with_tooltip("Better Bing Wallpaper")
        .with_icon(Icon::from_rgba(sys::icon_rgba(64), 64, 64).ok()?)
        .build()
        .ok()
}

/// Forwards tray-icon / menu events (delivered on crossbeam channels) into iced without polling.
fn tray_worker() -> impl iced::futures::Stream<Item = Message> {
    iced::stream::channel(16, |mut out: iced::futures::channel::mpsc::Sender<Message>| async move {
        let (tx, mut rx) = iced::futures::channel::mpsc::unbounded::<Message>();

        let menu_tx = tx.clone();
        std::thread::spawn(move || {
            while let Ok(ev) = MenuEvent::receiver().recv() {
                let _ = menu_tx.unbounded_send(Message::TrayMenu(ev.id.0));
            }
        });
        let show_tx = tx.clone();
        std::thread::spawn(move || {
            while let Ok(ev) = TrayIconEvent::receiver().recv() {
                if let TrayIconEvent::Click {
                    button: MouseButton::Left,
                    button_state: MouseButtonState::Up,
                    ..
                } = ev
                {
                    let _ = tx.unbounded_send(Message::TrayShow);
                }
            }
        });
        // A second launch of the exe signals this event: show the window instead of doing nothing.
        std::thread::spawn(move || {
            while sys::wait_for_show_request() {
                if show_tx.unbounded_send(Message::TrayShow).is_err() {
                    break;
                }
            }
        });

        while let Some(msg) = rx.next().await {
            let _ = out.send(msg).await;
        }
    })
}

impl App {
    fn new() -> (Self, Task<Message>) {
        let mut app = App {
            all: Vec::new(),
            entries: Vec::new(),
            query: String::new(),
            year: None,
            years: vec![ALL_YEARS.to_string()],
            month: None,
            day: None,
            months: vec![ALL_MONTHS.to_string()],
            days: vec![ALL_DAYS.to_string()],
            thumbs: HashMap::new(),
            selected: None,
            preview: None,
            pending_apply: None,
            generation: 0,
            autostart: sys::autostart_enabled(),
            auto_update: data::setting("autoupdate", true),
            update: UpdateState::Idle,
            last_update_check: None,
            visible: !std::env::args().any(|a| a == "--background"),
            settings_open: false,
            detail_epoch: 0,
            pictures_dir: data::wall_dir(),
            cache_dir: data::cache_dir(),
            cache_bytes: None,
            moving: None,
            choosing_folder: false,
            applying: 0,
            startup_scanned: false,
            cache_dialog_open: false,
            hidden: std::env::args().any(|a| a == "--background"),
            last_sync_ok: None,
            sync_failed: false,
            folder_problem: None,
            loading: Default::default(),
            failed_thumbs: Default::default(),
            preview_failed: None,
            last_first: usize::MAX,
            last_wheel: None,
            wheel_streak: 0,
            status: Status::Idle,
            syncing: false,
            progress: None,
            notice: None,
            notice_seq: 0,
            current: None,
            scroll: 0.0,
            scroll_target: 0.0,
            animating: false,
            last_frame: None,
            win_w: 1180.0,
            win_h: 720.0,
            gpu: data::load_gpu(),
            win: None,
            _tray: build_tray(),
            tab: Tab::All,
            favourites: data::load_favourites(),
            export_dialog_open: false,
            exporting: false,
            export_status: None,
            export_seq: 0,
            heart_empty: image::Handle::from_rgba(48, 48, sys::heart_rgba(48, false)),
            heart_filled: image::Handle::from_rgba(48, 48, sys::heart_rgba(48, true)),
        };
        // A move cut short last time (reboot, crash, forced exit) is finished now. It only moves
        // what is still in the old folder and never overwrites, so running it again is safe.
        let resume_move = match data::setting_str("move_from").map(PathBuf::from) {
            Some(from) if same_folder(&from, &data::wall_dir()) => {
                data::set_setting_str("move_from", None);
                Task::none()
            }
            // Whether the old folder is there is found out by the move itself, off the UI thread
            // (a disconnected network share can take many seconds to answer). If it is not there,
            // MoveDone keeps the note and says so, and the move is finished once it is back.
            Some(from) => {
                app.moving = Some((0, 0));
                Task::run(move_stream(from, data::wall_dir()), |message| message)
            }
            None => Task::none(),
        };
        // Remove what an earlier update left behind. Done here, before the update check starts,
        // so it can never delete a `.new` that the check is in the middle of downloading.
        update::clean_up();
        // Look for a new version of the app at startup (then once a day, from the ticker).
        let check_update = app.update_check_task();
        let task = Task::batch([
            resume_move,
            window::oldest().map(Message::WinId),
            Task::perform(async { data::scan() }, Message::Scanned),
            Task::perform(async { data::prune_cache() }, |_| Message::Trimmed),
            check_update,
        ]);
        (app, task)
    }

    fn subscription(&self) -> Subscription<Message> {
        let mut subs = vec![
            Subscription::run(tray_worker),
            Subscription::run(ticker),
            iced::event::listen_with(|event, _status, _window| match event {
                iced::Event::Keyboard(iced::keyboard::Event::KeyPressed {
                    key: iced::keyboard::Key::Named(named),
                    ..
                }) => {
                    use iced::keyboard::key::Named;
                    match named {
                        Named::PageUp => Some(Message::Nav(Nav::PageUp)),
                        Named::PageDown => Some(Message::Nav(Nav::PageDown)),
                        Named::Home => Some(Message::Nav(Nav::Home)),
                        Named::End => Some(Message::Nav(Nav::End)),
                        _ => None,
                    }
                }
                _ => None,
            }),
            window::close_requests().map(Message::CloseRequested),
            window::resize_events().map(|(_, size)| Message::Resized(size)),
        ];
        // Frame ticks only run while a scroll animation is in flight, so idle cost is zero.
        if self.animating {
            subs.push(window::frames().map(|_| Message::Frame));
        }
        Subscription::batch(subs)
    }

    fn preview_task(&self, i: usize) -> Task<Message> {
        // While the window has never been shown (started hidden in the tray) there is nothing to preview.
        if self.hidden {
            return Task::none();
        }
        let Some(e) = self.entries.get(i) else { return Task::none() };
        let (path, key) = (e.path.clone(), e.key());
        // Latest wins: clicking quickly through uncached pictures must not decode them all at
        // once (about 40 MB each). A job whose turn comes after a newer one was requested is skipped.
        static LATEST: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let ticket = LATEST.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
        Task::perform(
            async move {
                if LATEST.load(std::sync::atomic::Ordering::SeqCst) != ticket {
                    return PreviewReply::Skipped;
                }
                data::cached(&path, Kind::Preview)
                    .and_then(|p| std::fs::read(p).ok())
                    .map_or(PreviewReply::Failed, PreviewReply::Ready)
            },
            move |reply| Message::PreviewReady(key, reply),
        )
    }

    /// Key of the selected picture. Pictures are identified by date and size, never by their
    /// position in the list, so a late result can't land on the wrong picture after a reload.
    fn selected_key(&self) -> Option<String> {
        self.selected.and_then(|i| self.entries.get(i)).map(Entry::key)
    }

    fn is_current(&self, e: &Entry) -> bool {
        self.current.as_ref().is_some_and(|c| c.date == e.date && c.len == e.len)
    }

    fn is_favourite(&self, e: &Entry) -> bool {
        self.favourites.contains(&e.date)
    }

    fn fav_count(&self) -> usize {
        self.all.iter().filter(|e| self.is_favourite(e)).count()
    }

    fn heart_button(&self, date: String, fav: bool, size: f32) -> Element<'_, Message> {
        let handle = if fav { self.heart_filled.clone() } else { self.heart_empty.clone() };
        button(image(handle).width(Length::Fixed(size)).height(Length::Fixed(size)))
            .padding(0)
            .on_press(Message::ToggleFavourite(date))
            .style(|_: &Theme, _| button::Style::default())
            .into()
    }

    /// Replaces the full list (after a scan or sync). Thumbnails already loaded are kept (no
    /// flicker); only new pictures get a thumbnail job.
    fn load(&mut self, entries: Vec<Entry>, keep_date: Option<String>) -> Task<Message> {
        self.all = entries;
        self.current = self.find_current();
        self.refilter(keep_date, false)
    }

    /// Rebuilds the drop-down choices. Each drop-down offers only the values that still have
    /// pictures given the *other two* selections (cascading), and always includes its own
    /// current selection.
    fn rebuild_options(&mut self) {
        use std::collections::BTreeSet;
        let (mut years, mut months, mut days) = (BTreeSet::new(), BTreeSet::new(), BTreeSet::new());
        for e in self.all.iter().filter(|e| self.tab == Tab::All || self.is_favourite(e)) {
            let (y, m, d) = date_parts(&e.date);
            let ok_y = self.year.as_deref().is_none_or(|s| s == y);
            let ok_m = self.month.is_none_or(|s| s == m);
            let ok_d = self.day.is_none_or(|s| s == d);
            if ok_m && ok_d {
                years.insert(y.to_string());
            }
            if ok_y && ok_d {
                months.insert(m);
            }
            if ok_y && ok_m {
                days.insert(d);
            }
        }
        years.extend(self.year.clone());
        months.extend(self.month);
        days.extend(self.day);

        self.years = std::iter::once(ALL_YEARS.to_string()).chain(years.into_iter().rev()).collect();
        self.months = std::iter::once(ALL_MONTHS.to_string())
            .chain(months.into_iter().filter_map(|m| (m as usize).checked_sub(1).and_then(|i| data::MONTHS.get(i)).map(|s| s.to_string())))
            .collect();
        self.days = std::iter::once(ALL_DAYS.to_string()).chain(days.into_iter().map(|d| d.to_string())).collect();
    }

    fn filters_active(&self) -> bool {
        !self.query.trim().is_empty() || self.year.is_some() || self.month.is_some() || self.day.is_some()
    }

    /// Rebuilds the visible list from `all` using the search text, year, month and day filters.
    /// Year, month and day are independent: a day on its own matches that day of every month
    /// and year; a month and day match across all years; and so on.
    fn refilter(&mut self, keep_date: Option<String>, reset_scroll: bool) -> Task<Message> {
        self.rebuild_options();
        let query = self.query.trim().to_lowercase();
        let words: Vec<&str> = query.split_whitespace().collect();
        self.entries = self
            .all
            .iter()
            .filter(|e| self.tab == Tab::All || self.is_favourite(e))
            .filter(|e| {
                let (y, m, d) = date_parts(&e.date);
                self.year.as_deref().is_none_or(|s| s == y)
                    && self.month.is_none_or(|s| s == m)
                    && self.day.is_none_or(|s| s == d)
            })
            .filter(|e| words.is_empty() || matches_query(e, &words))
            .cloned()
            .collect();

        self.selected = keep_date
            .and_then(|d| self.entries.iter().position(|e| e.date == d))
            .or(if self.entries.is_empty() { None } else { Some(0) });
        let sel = self.selected_key();
        if self.preview.as_ref().map(|(k, _)| k) != sel.as_ref() {
            self.preview = None;
        }
        if reset_scroll {
            self.scroll = 0.0;
            self.scroll_target = 0.0;
            self.animating = false;
            self.last_frame = None;
        }
        self.clamp_scroll();

        // Queued jobs carry row numbers from the old list; start over so they are re-ranked.
        data::clear_queue();
        self.loading.clear();
        self.failed_thumbs.clear();
        self.preview_failed = None;
        self.generation += 1;
        let mut tasks = vec![self.ensure_thumbs(true)];
        if let (Some(i), None) = (self.selected, &self.preview) {
            tasks.push(self.preview_task(i));
        }
        Task::batch(tasks)
    }

    /// First visible row and how many rows are on screen (plus a little slack).
    fn visible_rows(&self) -> (usize, usize) {
        let first = ((self.scroll - GRID_PAD_Y).max(0.0) / ROW_STRIDE).floor() as usize;
        (first, (self.viewport_height() / ROW_STRIDE).ceil() as usize + 2)
    }

    /// Keeps thumbnails only for what is on screen or about to be: asks for the visible rows (plus
    /// 3 rows either side) and drops thumbnails more than 12 rows away. Memory therefore stays
    /// flat however many pictures there are, and a cold cache only ever generates what you look
    /// at. The worker threads decide the order, always preferring what is on screen right now.
    fn ensure_thumbs(&mut self, force: bool) -> Task<Message> {
        if self.hidden {
            return Task::none(); // started in the tray: nothing to show yet
        }
        let (first, count) = self.visible_rows();
        if !force && first == self.last_first {
            return Task::none();
        }
        self.last_first = first;
        data::set_view(first, count, self.scroll_target >= self.scroll);

        let n = self.entries.len();
        let range = |rows_before: usize, rows_after: usize| {
            let lo = (first.saturating_sub(rows_before) * COLUMNS).min(n);
            let hi = ((first + count + rows_after) * COLUMNS).min(n);
            lo..hi
        };
        // The picture in the hero card and the selected one always keep their thumbnails.
        let pinned: Vec<Entry> = self
            .current
            .iter()
            .cloned()
            .chain(self.selected.and_then(|i| self.entries.get(i)).cloned())
            .collect();

        let mut keep: std::collections::HashSet<String> = self.entries[range(12, 12)].iter().map(Entry::key).collect();
        keep.extend(pinned.iter().map(Entry::key));
        self.thumbs.retain(|k, _| keep.contains(k));

        // (picture, row in the grid, pinned?). Pinned first, so a picture that is both pinned and
        // visible is requested once, with top priority.
        let mut wanted: Vec<(&Entry, usize, bool)> = pinned.iter().map(|e| (e, 0, true)).collect();
        wanted.extend(range(3, 3).map(|i| (&self.entries[i], i / COLUMNS, false)));

        let mut seen = std::collections::HashSet::new();
        let mut requests = Vec::new();
        for (e, row, pin) in wanted {
            let key = e.key();
            if self.thumbs.contains_key(&key)
                || self.loading.contains(&key)
                || self.failed_thumbs.contains(&key)
                || !seen.insert(key.clone())
            {
                continue;
            }
            requests.push((key, e.path.clone(), row, pin));
        }
        let generation = self.generation;
        let mut tasks = Vec::new();
        for (key, path, row, pin) in requests {
            self.loading.insert(key.clone());
            tasks.push(Task::perform(data::request_thumb(path, row, pin), move |outcome| {
                let reply = match outcome {
                    // Pixels were decoded on a worker thread; wrapping them is free.
                    data::ThumbOutcome::Ready(w, h, px) => ThumbReply::Ready(image::Handle::from_rgba(w, h, px)),
                    data::ThumbOutcome::Dropped => ThumbReply::Dropped,
                    data::ThumbOutcome::Failed => ThumbReply::Failed,
                };
                Message::Thumb(generation, key, reply)
            }));
        }
        Task::batch(tasks)
    }

    /// Eases the grid towards `target` (clamped to the scrollable range).
    fn scroll_to(&mut self, target: f32) -> Task<Message> {
        let target = target.clamp(0.0, self.max_scroll()).round();
        if (target - self.scroll).abs() > 0.5 {
            self.scroll_target = target;
            if !self.animating {
                self.animating = true;
                self.last_frame = None;
            }
        }
        Task::none()
    }

    fn clamp_scroll(&mut self) {
        let max = self.max_scroll();
        self.scroll = self.scroll.clamp(0.0, max);
        self.scroll_target = self.scroll_target.clamp(0.0, max);
    }

    /// Asks GitHub whether a newer version exists (at most once a day; retried sooner if the
    /// check itself failed). Does nothing when updates are off or this is a developer build.
    fn update_check_task(&mut self) -> Task<Message> {
        if !self.auto_update || !update::can_self_update() || !matches!(self.update, UpdateState::Idle) {
            return Task::none();
        }
        self.last_update_check = Some(std::time::SystemTime::now());
        self.update = UpdateState::Checking;
        Task::perform(async { update::check() }, Message::UpdateChecked)
    }

    /// Busy means: downloading, moving pictures, changing the wallpaper, or a folder picker open.
    /// An update never installs (and exits) in the middle of any of these.
    fn busy(&self) -> bool {
        self.syncing
            || self.moving.is_some()
            || self.applying > 0
            || self.choosing_folder
            || self.cache_dialog_open
            || self.export_dialog_open
            || self.exporting
    }

    /// Installs a downloaded update if the window is closed and the app is idle. Called whenever
    /// the app becomes idle, so an update that had to wait goes in at the first quiet moment.
    fn maybe_install(&mut self) -> Task<Message> {
        if self.auto_update && matches!(self.update, UpdateState::Ready(..)) && !self.visible && !self.busy() {
            self.install_update()
        } else {
            Task::none()
        }
    }

    /// Puts the downloaded version in place and starts it. The new copy opens hidden in the tray
    /// when this one is hidden, so an update never pops a window up by itself.
    fn install_update(&mut self) -> Task<Message> {
        let UpdateState::Ready(version, path) = &self.update else { return Task::none() };
        let version = version.clone();
        match update::install(path) {
            Ok(exe) => {
                if sys::start_new_copy(&exe, !self.visible) {
                    iced::exit()
                } else {
                    self.update = UpdateState::Idle;
                    self.status = Status::Err(format!("Version {version} is installed. Restart the app to use it."));
                    Task::none()
                }
            }
            Err(e) => {
                self.update = UpdateState::Idle;
                self.status = Status::Err(format!("Update failed: {e}"));
                Task::none()
            }
        }
    }

    fn sync_task(&mut self) -> Task<Message> {
        // Never download while pictures are being moved, or while a new folder is being chosen.
        if self.moving.is_some() || self.choosing_folder {
            return Task::none();
        }
        self.syncing = true;
        self.progress = None;
        Task::run(sync_stream(), |message| message)
    }

    fn show_window(&mut self) -> Task<Message> {
        let Some(id) = self.win else { return Task::none() };
        // The wallpaper may have been changed outside the app while we were in the tray.
        self.current = self.find_current();
        // First time the window is shown after a hidden start: load what it displays now.
        self.visible = true;
        let first_show = std::mem::replace(&mut self.hidden, false);
        let thumbs = if first_show { self.ensure_thumbs(true) } else { Task::none() };
        let reload = match self.selected {
            Some(i) if self.preview.is_none() => self.preview_task(i),
            _ => Task::none(),
        };
        // Opening the window is also a good moment to look for a new day.
        let sync = if self.syncing { Task::none() } else { self.sync_task() };
        Task::batch([
            window::set_mode(id, window::Mode::Windowed),
            window::minimize(id, false),
            window::gain_focus(id),
            reload,
            thumbs,
            sync,
        ])
    }

    fn apply(&mut self, i: usize) -> Task<Message> {
        let Some(e) = self.entries.get(i) else { return Task::none() };
        self.applying += 1;
        let (path, date) = (e.path.clone(), e.date.clone());
        Task::perform(
            async move { sys::set_wallpaper(&path).map(|_| date) },
            Message::WallpaperSet,
        )
    }

    /// The newest picture date in the folder (`YYYY-MM-DD`, so text order is date order).
    fn newest_date(&self) -> Option<String> {
        self.all.iter().map(|e| e.date.as_str()).max().map(str::to_string)
    }

    /// Records that the wallpaper is settled up to the newest picture on disk. Stored as the
    /// newest date, not the date of the picture just applied: a picture picked by hand from an
    /// older day must not make the newest one look unapplied at the next start.
    fn note_applied(&self) {
        let Some(newest) = self.newest_date() else { return };
        if data::setting_str("last_applied").is_none_or(|stored| stored < newest) {
            data::set_setting_str("last_applied", Some(&newest));
        }
    }

    /// At startup: if a picture newer than the last one applied is on disk (downloaded just
    /// before the app was closed or the PC shut down), make it the wallpaper now.
    fn apply_missed(&mut self) -> Task<Message> {
        let Some(newest) = self.newest_date() else {
            // An empty folder (a fresh install): whatever arrives from now on is new. Without this
            // a first download cut short by closing the app would look like "first start with this
            // version" next time, and never be applied.
            if data::setting_str("last_applied").is_none() {
                data::set_setting_str("last_applied", Some("0000-00-00"));
            }
            return Task::none();
        };
        match data::setting_str("last_applied") {
            // First start with this version: nothing is known to be missed, and replacing a
            // wallpaper the user picked would break the "your pick stays" promise.
            None => {
                data::set_setting_str("last_applied", Some(&newest));
                Task::none()
            }
            Some(last) if last < newest => {
                if self.current.as_ref().is_some_and(|c| c.date == newest) {
                    data::set_setting_str("last_applied", Some(&newest)); // already on screen
                    Task::none()
                } else {
                    self.apply_date(&newest)
                }
            }
            Some(_) => Task::none(),
        }
    }

    /// Applies the picture of the given date, whether or not the filters currently show it.
    fn apply_date(&mut self, date: &str) -> Task<Message> {
        let Some(e) = self.all.iter().find(|e| e.date == date) else { return Task::none() };
        let (path, date) = (e.path.clone(), e.date.clone());
        self.applying += 1;
        Task::perform(async move { sys::set_wallpaper(&path).map(|_| date) }, Message::WallpaperSet)
    }

    fn update(&mut self, message: Message) -> Task<Message> {
        // The software renderer repaints only the areas it thinks changed, and when the text in the
        // right-hand pane changes it can leave the edges of the old letters behind. For messages that
        // change that pane, nudge its background colour (by an invisible 1/255) so the whole pane is
        // repainted. Scrolling and thumbnail loading do not touch the pane and are left alone,
        // except the thumbnail of the selected picture, which the pane shows until its preview is
        // ready. The status line can change after almost any message (a failed install, a folder
        // problem, a refused setting), so a change in it triggers the repaint as well (below).
        let selected_thumb = match &message {
            Message::Thumb(_, key, _) => {
                self.selected.and_then(|i| self.entries.get(i)).is_some_and(|e| e.key() == *key)
            }
            _ => false,
        };
        let pane_changes = selected_thumb
            || matches!(
            message,
            Message::Select(_)
                | Message::SelectCurrent
                | Message::PreviewReady(..)
                | Message::OpenSettings
                | Message::CloseSettings
                | Message::Scanned(_)
                | Message::Reloaded(_)
                | Message::WallpaperSet(_)
                | Message::Query(_)
                | Message::Year(_)
                | Message::Month(_)
                | Message::Day(_)
                | Message::ClearFilters
                | Message::CacheSized(_)
                | Message::CacheCleared(_)
                | Message::MoveProgress(..)
                | Message::MoveDone(..)
                | Message::Synced(_)
                | Message::UpdateDownloaded(_)
                | Message::ToggleAutostart(_)
                | Message::ToggleAutoUpdate(_)
                | Message::CacheDirChecked(..)
                | Message::SwitchTab(_)
                | Message::ToggleFavourite(_)
        );
        let status_before = self.status.clone();
        let task = self.update_inner(message);
        // One step at most: the colour flips on odd/even, so two steps would cancel out.
        if pane_changes || self.status != status_before {
            self.detail_epoch = self.detail_epoch.wrapping_add(1);
        }
        task
    }

    fn update_inner(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::Query(q) => {
                self.query = q;
                let keep = self.selected.and_then(|i| self.entries.get(i)).map(|e| e.date.clone());
                self.refilter(keep, true)
            }
            Message::Year(label) => {
                self.year = (label != ALL_YEARS).then_some(label);
                let keep = self.selected.and_then(|i| self.entries.get(i)).map(|e| e.date.clone());
                self.refilter(keep, true)
            }
            Message::Month(label) => {
                self.month = data::MONTHS.iter().position(|m| *m == label).map(|i| i as u32 + 1);
                let keep = self.selected.and_then(|i| self.entries.get(i)).map(|e| e.date.clone());
                self.refilter(keep, true)
            }
            Message::Day(label) => {
                self.day = label.parse().ok();
                let keep = self.selected.and_then(|i| self.entries.get(i)).map(|e| e.date.clone());
                self.refilter(keep, true)
            }
            Message::ClearFilters => {
                self.query.clear();
                self.year = None;
                self.month = None;
                self.day = None;
                let keep = self.selected.and_then(|i| self.entries.get(i)).map(|e| e.date.clone());
                self.refilter(keep, true)
            }
            Message::SelectCurrent => {
                let Some(date) = self.current.as_ref().map(|c| c.date.clone()) else { return Task::none() };
                // The wallpaper may be hidden by the filters or the Favourites tab; if so, show All
                // and clear filters first.
                let task = if self.entries.iter().any(|e| e.date == date) {
                    self.selected = self.entries.iter().position(|e| e.date == date);
                    self.status = Status::Idle;
                    self.selected.map_or_else(Task::none, |i| self.preview_task(i))
                } else {
                    self.tab = Tab::All;
                    self.query.clear();
                    self.year = None;
                    self.month = None;
                    self.day = None;
                    self.status = Status::Idle;
                    self.refilter(Some(date), true)
                };
                if let Some(i) = self.selected {
                    let _ = self.scroll_to((i / COLUMNS) as f32 * ROW_STRIDE);
                }
                task
            }
            Message::WinId(id) => {
                self.win = id;
                Task::none()
            }
            Message::Scanned(entries) => {
                let keep = self.selected.and_then(|i| self.entries.get(i)).map(|e| e.date.clone());
                let load = self.load(entries, keep);
                let catch_up = if self.startup_scanned { Task::none() } else { self.apply_missed() };
                self.startup_scanned = true;
                // Cheap date check against Bing; downloads missed days only when needed.
                let sync = if self.syncing { Task::none() } else { self.sync_task() };
                Task::batch([load, catch_up, sync])
            }
            Message::AutoSync => {
                // The ticker fires every 10 minutes. Sync when the last good check is over 2 hours
                // old (wall clock, so time spent asleep counts) or the last attempt failed, e.g.
                // because the network was not up yet after waking.
                let update_due = self
                    .last_update_check
                    .is_none_or(|t| t.elapsed().map_or(true, |d| d.as_secs() >= 24 * 60 * 60));
                let update = if update_due { self.update_check_task() } else { Task::none() };
                let due = self.sync_failed
                    || self.last_sync_ok.is_none_or(|t| t.elapsed().map_or(true, |d| d.as_secs() >= 2 * 60 * 60));
                let sync = if self.syncing || !due { Task::none() } else { self.sync_task() };
                Task::batch([sync, update])
            }
            Message::ToggleAutoUpdate(on) => {
                self.auto_update = on;
                data::set_setting("autoupdate", on);
                if on {
                    // A check or download still running from before keeps going and is used;
                    // a new check starts only when nothing is under way.
                    if matches!(self.update, UpdateState::Idle) {
                        self.last_update_check = None;
                    }
                    self.update_check_task()
                } else {
                    // Off means off: a downloaded update that has not been installed is thrown
                    // away. Leave Ready first, so nothing can install the file while it goes.
                    // A check or download still running is discarded when it reports back.
                    if matches!(self.update, UpdateState::Ready(..)) {
                        if let UpdateState::Ready(_, path) = std::mem::replace(&mut self.update, UpdateState::Idle) {
                            let _ = std::fs::remove_file(&path);
                        }
                    }
                    Task::none()
                }
            }
            Message::UpdateChecked(result) => match result {
                Ok(Some(release)) if self.auto_update => {
                    self.update = UpdateState::Downloading;
                    let version = release.version.clone();
                    Task::perform(
                        async move { update::download(&release).map(|path| (version, path)) },
                        Message::UpdateDownloaded,
                    )
                }
                Ok(_) => {
                    // Up to date, or auto-update was switched off while asking.
                    self.update = UpdateState::Idle;
                    Task::none()
                }
                Err(_) => {
                    // Offline or GitHub unreachable: try again at the next 10-minute tick.
                    self.update = UpdateState::Idle;
                    self.last_update_check = None;
                    Task::none()
                }
            },
            Message::UpdateDownloaded(result) => match result {
                Ok((_, path)) if !self.auto_update => {
                    // Switched off while downloading: throw the file away.
                    self.update = UpdateState::Idle;
                    let _ = std::fs::remove_file(&path);
                    Task::none()
                }
                Ok((version, path)) => {
                    self.update = UpdateState::Ready(version, path);
                    // In the tray: install as soon as the app is idle. On screen: wait for "Update"
                    // or for the window to be closed.
                    self.maybe_install()
                }
                Err(e) => {
                    self.update = UpdateState::Idle;
                    if self.auto_update {
                        self.status = Status::Err(format!("Update download failed: {e}"));
                    }
                    Task::none()
                }
            },
            Message::InstallUpdate => {
                if self.busy() || !self.auto_update {
                    Task::none() // the button is disabled while busy; this is a second guard
                } else {
                    self.install_update()
                }
            }
            Message::MaybeInstall => self.maybe_install(),
            Message::Reapplied => {
                self.applying = self.applying.saturating_sub(1);
                self.maybe_install()
            }
            Message::OpenSettings => {
                self.settings_open = true;
                // An error from earlier (another screen, an old attempt) does not belong here.
                self.status = Status::Idle;
                self.pictures_dir = data::wall_dir();
                self.cache_dir = data::cache_dir();
                self.cache_bytes = None;
                let dir = self.cache_dir.clone();
                Task::perform(async move { data::cache_size(&dir) }, Message::CacheSized)
            }
            Message::CloseSettings => {
                self.settings_open = false;
                Task::none()
            }
            Message::CacheSized(bytes) => {
                self.cache_bytes = Some(bytes);
                Task::none()
            }
            Message::ChoosePicturesDir => {
                if self.exporting || self.export_dialog_open {
                    return Task::none();
                }
                // No sync may start until the choice is made (see `sync_task`).
                self.choosing_folder = true;
                self.status = Status::Idle;
                let start = self.pictures_dir.clone();
                Task::perform(
                    async move {
                        rfd::FileDialog::new()
                            .set_title("Choose the folder for your pictures")
                            .set_directory(&start)
                            .pick_folder()
                    },
                    Message::PicturesDirChosen,
                )
            }
            Message::PicturesDirChosen(None) => {
                self.choosing_folder = false;
                self.maybe_install()
            }
            Message::PicturesDirChosen(Some(new)) => {
                let old = data::wall_dir();
                if same_folder(&old, &new) {
                    self.choosing_folder = false;
                    return Task::none();
                }
                // Checking the folder, counting the pictures and asking all happen off the UI
                // thread: on a slow network folder they can take a while.
                Task::perform(
                    async move {
                        if let Err(e) = data::check_picture_dir(&new) {
                            return Message::FolderRefused(format!("Can't save pictures in that folder: {e}"));
                        }
                        let count = data::count_pictures(&old);
                        if count == 0 {
                            // Nothing to move: just start using the new folder.
                            return Message::MoveAnswer(new, Some(false), 0);
                        }
                        let answer = rfd::MessageDialog::new()
                            .set_title("Move your pictures?")
                            .set_level(rfd::MessageLevel::Info)
                            .set_description(format!(
                                "Move the {count} pictures from\n{}\nto\n{}?\n\n\
                                 Yes moves them to the new folder.\n\
                                 No leaves them where they are and saves new pictures in the new folder.\n\
                                 Cancel keeps the current folder.",
                                old.display(),
                                new.display()
                            ))
                            .set_buttons(rfd::MessageButtons::YesNoCancel)
                            .show();
                        let choice = match answer {
                            rfd::MessageDialogResult::Yes => Some(true),
                            rfd::MessageDialogResult::No => Some(false),
                            _ => None,
                        };
                        Message::MoveAnswer(new, choice, count)
                    },
                    |message| message,
                )
            }
            Message::FolderRefused(reason) => {
                self.choosing_folder = false;
                self.status = Status::Err(reason);
                self.maybe_install()
            }
            Message::MoveAnswer(_, None, _) => {
                self.choosing_folder = false;
                self.maybe_install()
            }
            Message::MoveAnswer(new, Some(false), _) => {
                self.choosing_folder = false;
                data::set_wall_dir(&new);
                self.pictures_dir = new;
                self.folder_problem = None; // a different folder: the next sync says whether it works
                // Shows the new folder's pictures and downloads Bing's recent ones into it.
                Task::perform(async { data::scan() }, Message::Scanned)
            }
            Message::MoveAnswer(new, Some(true), count) => {
                self.choosing_folder = false;
                let old = data::wall_dir();
                data::set_wall_dir(&new);
                // Remembered until the move finishes, so a move cut short by a reboot or a crash
                // is picked up again at the next start.
                data::set_setting_str("move_from", Some(&old.to_string_lossy()));
                self.pictures_dir = new.clone();
                self.folder_problem = None; // a different folder: the next sync says whether it works
                self.moving = Some((0, count));
                Task::run(move_stream(old, new), |message| message)
            }
            Message::MoveProgress(done, total) => {
                self.moving = Some((done, total));
                Task::none()
            }
            Message::MoveDone(old, new, old_there, result) => {
                self.moving = None;
                // The "move in progress" note goes once the move has run, or once the old folder
                // has been switched back to. If the old folder vanished, it stays (see below).
                // (`old_there` was checked by the move's own thread: on a disconnected network
                // share that check can take many seconds, which the window must not wait for.)
                if result.is_ok() || old_there {
                    data::set_setting_str("move_from", None);
                }
                if result.is_err() && !old_there {
                    // The old folder is gone (an unplugged drive): switching back to it would leave
                    // nothing usable, so keep the new folder and finish the move when it returns.
                    self.status = Status::Err(format!(
                        "Some pictures are still in {}, which isn't available. They will be moved when it is.",
                        old.display()
                    ));
                    // New pictures go to the new folder meanwhile; the move held them back.
                    let sync = if self.syncing { Task::none() } else { self.sync_task() };
                    let install = self.maybe_install();
                    return Task::batch([sync, install]);
                }
                let report = match result {
                    Ok(r) if r.moved + r.copied + r.skipped == 0 && r.failed > 0 => {
                        // Every picture failed: going back is better than an empty new folder.
                        data::set_wall_dir(&old);
                        self.pictures_dir = old.clone();
                        self.folder_problem = None; // a different folder: the next sync says whether it works
                        self.status = Status::Err(format!(
                            "None of the pictures could be moved, so the folder was not changed. They are still in {}.",
                            old.display()
                        ));
                        return self.maybe_install();
                    }
                    Ok(r) => r,
                    Err(e) => {
                        // Nothing was moved (the folder could not be created or read): keep using
                        // the old folder, as if the change had not been made.
                        data::set_wall_dir(&old);
                        self.pictures_dir = old;
                        self.folder_problem = None; // a different folder: the next sync says whether it works
                        self.status = Status::Err(format!("Could not move the pictures, so the folder was not changed: {e}"));
                        return self.maybe_install();
                    }
                };
                let plural = |n: usize| if n == 1 { "" } else { "s" };
                let mut note = format!("Moved {} picture{}", report.moved, plural(report.moved));
                if report.skipped > 0 {
                    note.push_str(&format!(", {} already there", report.skipped));
                }
                // A resumed move with nothing left to do has nothing to report.
                let touched = report.moved + report.copied + report.skipped + report.failed;
                let notice = if touched == 0 { Task::none() } else { self.notify(note) };
                // Problems are spelled out where they stay visible (Settings and the status line),
                // with the old folder's path, since that is where the pictures in question are.
                let mut problems = Vec::new();
                if report.failed > 0 {
                    problems.push(format!(
                        "{} picture{} could not be moved and {} still in {}",
                        report.failed,
                        plural(report.failed),
                        if report.failed == 1 { "is" } else { "are" },
                        old.display()
                    ));
                }
                if report.copied > 0 {
                    problems.push(format!(
                        "{} picture{} copied, but the original{} could not be deleted from {} (another program may have {} open)",
                        report.copied,
                        if report.copied == 1 { " was" } else { "s were" },
                        plural(report.copied),
                        old.display(),
                        if report.copied == 1 { "it" } else { "them" }
                    ));
                }
                if report.details_left > 0 {
                    problems.push(format!(
                        "the details (place and photographer) of {} picture{} could not be copied and are still in {}",
                        report.details_left,
                        plural(report.details_left),
                        old.display()
                    ));
                }
                self.status = if problems.is_empty() {
                    Status::Idle
                } else {
                    let mut text = problems.join(". ") + ".";
                    if let Some(first) = text.get(..1) {
                        text = first.to_uppercase() + &text[1..];
                    }
                    Status::Err(text)
                };
                // Windows still points at the old file if the wallpaper was one of the moved
                // pictures; point it at the same picture in its new place.
                let reapply = match sys::current_wallpaper() {
                    Some(cur) if cur.parent().is_some_and(|p| same_folder(p, &old)) => {
                        match cur.file_name().map(|n| new.join(n)).filter(|p| p.exists()) {
                            Some(moved) => {
                                self.applying += 1;
                                Task::perform(async move { sys::set_wallpaper(&moved) }, |_| Message::Reapplied)
                            }
                            None => Task::none(),
                        }
                    }
                    _ => Task::none(),
                };
                // Any download held back during the move can happen now.
                let sync = if self.syncing { Task::none() } else { self.sync_task() };
                Task::batch([notice, reapply, Task::perform(async { data::scan() }, Message::Reloaded), sync])
            }
            Message::ChooseCacheDir => {
                self.cache_dialog_open = true;
                let start = self.cache_dir.clone();
                Task::perform(
                    async move {
                        rfd::FileDialog::new()
                            .set_title("Choose the folder for the thumbnail cache")
                            .set_directory(&start)
                            .pick_folder()
                    },
                    Message::CacheDirChosen,
                )
            }
            Message::CacheDirChosen(None) => {
                self.cache_dialog_open = false;
                self.maybe_install()
            }
            Message::CacheDirChosen(Some(new)) => {
                if same_folder(&data::cache_dir(), &new) {
                    self.cache_dialog_open = false;
                    return self.maybe_install();
                }
                // Refuse a folder the app cannot write to, rather than switching and failing later.
                // The test write runs off the UI thread (a network folder can be slow to answer);
                // the change counts as under way until it reports back.
                Task::perform(
                    async move {
                        let ok = data::check_cache_dir(&new);
                        (new, ok)
                    },
                    |(new, ok)| Message::CacheDirChecked(new, ok),
                )
            }
            Message::CacheDirChecked(new, ok) => {
                self.cache_dialog_open = false;
                if let Err(e) = ok {
                    self.status = Status::Err(format!("Can't use that folder for the cache: {e}"));
                    return self.maybe_install();
                }
                let old = data::cache_dir();
                data::set_cache_dir(&new);
                self.cache_dir = new.clone();
                self.cache_bytes = None;
                self.status = Status::Idle;
                // The old copies are not needed any more: everything in the cache can be made again.
                self.preview = None;
                let reload = self.selected.map_or_else(Task::none, |i| self.preview_task(i));
                Task::batch([
                    Task::perform(async move { data::clear_cache(&old) }, |_| Message::Trimmed),
                    Task::perform(async move { data::cache_size(&new) }, Message::CacheSized),
                    reload,
                ])
            }
            Message::ClearCache => {
                let dir = self.cache_dir.clone();
                self.preview = None;
                Task::perform(async move { data::clear_cache(&dir) }, Message::CacheCleared)
            }
            Message::CacheCleared(freed) => {
                self.cache_bytes = Some(0);
                self.status = Status::Idle;
                let notice = self.notify(format!("Cleared the cache ({} freed)", human_bytes(freed)));
                let reload = self.selected.map_or_else(Task::none, |i| self.preview_task(i));
                Task::batch([notice, reload])
            }
            Message::ToggleAutostart(on) => {
                if sys::set_autostart(on) {
                    self.autostart = on;
                } else {
                    self.status = Status::Err("Could not change the startup setting".into());
                }
                Task::none()
            }
            Message::Reloaded(entries) => {
                let keep = self.selected.and_then(|i| self.entries.get(i)).map(|e| e.date.clone());
                let load = self.load(entries, keep);
                // A new day was just downloaded: make it the wallpaper, as the old script did.
                let apply = match self.pending_apply.take() {
                    Some(date) => self.apply_date(&date),
                    None => Task::none(),
                };
                // If an apply just started the app is still busy, and this does nothing.
                let install = self.maybe_install();
                Task::batch([load, apply, install])
            }
            Message::Synced(result) => {
                self.syncing = false;
                self.progress = None;
                self.sync_failed = result.as_ref().map_or(true, |r| r.failed > 0 || r.folder.is_some());
                // The picture folder itself is the problem (not the connection): say so, with the
                // reason, in the status line (also shown at the top of Settings).
                let folder = result.as_ref().ok().and_then(|r| r.folder.clone());
                let old_message = self.folder_problem.as_ref().map(|e| format!("Can't save pictures: {e}"));
                match &folder {
                    Some(e) => self.status = Status::Err(format!("Can't save pictures: {e}")),
                    // Fixed since: drop the old message, but only if nothing else replaced it.
                    None if matches!((&self.status, &old_message), (Status::Err(s), Some(m)) if s == m) => {
                        self.status = Status::Idle;
                    }
                    None => {}
                }
                self.folder_problem = folder;
                if result.is_ok() {
                    self.last_sync_ok = Some(std::time::SystemTime::now());
                }
                match result {
                    Ok(r) if r.downloaded + r.sidecars > 0 => {
                        self.pending_apply = r.apply;
                        let reload = Task::perform(async { data::scan() }, Message::Reloaded);
                        if r.downloaded > 0 {
                            // Shown briefly in the sidebar header, next to the download progress.
                            self.notice_seq += 1;
                            let id = self.notice_seq;
                            self.notice = Some(format!(
                                "Downloaded {} new picture{}",
                                r.downloaded,
                                if r.downloaded == 1 { "" } else { "s" }
                            ));
                            let clear = Task::perform(
                                async {
                                    std::thread::sleep(std::time::Duration::from_secs(6));
                                },
                                move |_| Message::ClearNotice(id),
                            );
                            Task::batch([reload, clear])
                        } else {
                            reload
                        }
                    }
                    // Failures show in the header ("Can't reach Bing. Will retry shortly.") and in
                    // the empty-grid message, so they need no extra line here.
                    _ => self.maybe_install(),
                }
            }
            Message::ClearNotice(id) => {
                if id == self.notice_seq {
                    self.notice = None;
                }
                Task::none()
            }
            Message::Thumb(generation, key, reply) => {
                // A reply from before the list last changed must not clear the "in flight" mark
                // of a newer request for the same picture, nor mark it as failed.
                let current = generation == self.generation;
                if current {
                    self.loading.remove(&key);
                }
                match reply {
                    ThumbReply::Ready(h) => {
                        self.thumbs.insert(key, h);
                    }
                    ThumbReply::Failed if current => {
                        self.failed_thumbs.insert(key);
                    }
                    _ => {}
                }
                // Drops anything that finished after the user had already scrolled away.
                self.ensure_thumbs(true)
            }
            Message::PreviewReady(key, reply) => {
                if self.selected_key().as_deref() == Some(key.as_str()) {
                    match reply {
                        PreviewReply::Ready(p) => {
                            self.preview_failed = None;
                            self.preview = Some((key, image::Handle::from_bytes(p)));
                        }
                        PreviewReply::Failed => self.preview_failed = Some(key),
                        // Replaced by a newer request: never let it clear a good preview.
                        PreviewReply::Skipped => {}
                    }
                }
                Task::none()
            }
            Message::Select(i) => {
                self.selected = Some(i);
                self.status = Status::Idle;
                self.preview_task(i)
            }
            Message::SetWallpaper => match self.selected {
                Some(i) => self.apply(i),
                None => Task::none(),
            },
            Message::WallpaperSet(result) => {
                self.applying = self.applying.saturating_sub(1);
                self.status = match result {
                    Ok(date) => {
                        self.current = self.all.iter().find(|e| e.date == date).cloned();
                        self.note_applied();
                        Status::Ok(format!("Wallpaper set to {}", pretty_date(&date, true)))
                    }
                    Err(e) => Status::Err(e),
                };
                self.maybe_install()
            }
            Message::Wheel(delta) => {
                // Spinning the wheel quickly accelerates, so a long history stays easy to cross.
                let now = std::time::Instant::now();
                let quick = self.last_wheel.is_some_and(|t| now.duration_since(t).as_millis() < 150);
                self.wheel_streak = if quick { (self.wheel_streak + 1).min(10) } else { 0 };
                self.last_wheel = Some(now);
                let boost = 1.0 + self.wheel_streak as f32 * 0.4;
                let step = match delta {
                    mouse::ScrollDelta::Lines { y, .. } => y * WHEEL_STEP * boost,
                    mouse::ScrollDelta::Pixels { y, .. } => y,
                };
                self.scroll_to(self.scroll_target - step)
            }
            Message::Nav(nav) => {
                let page = self.viewport_height() * 0.9;
                let max = self.max_scroll();
                self.scroll_to(match nav {
                    Nav::PageUp => self.scroll_target - page,
                    Nav::PageDown => self.scroll_target + page,
                    Nav::Home => 0.0,
                    Nav::End => max,
                })
            }
            Message::SyncProgress(p) => {
                self.progress = Some(p);
                Task::none()
            }
            Message::Frame => {
                // Use the real clock: the frame timestamp can be stale when frames are slow.
                let now = std::time::Instant::now();
                let dt = self
                    .last_frame
                    .map(|t| now.saturating_duration_since(t).as_secs_f32())
                    .unwrap_or(1.0 / 60.0)
                    .min(0.25);
                self.last_frame = Some(now);
                self.scroll += (self.scroll_target - self.scroll) * (1.0 - (-dt / SCROLL_TAU).exp());
                if (self.scroll_target - self.scroll).abs() < 0.5 {
                    self.scroll = self.scroll_target;
                    self.animating = false;
                    self.last_frame = None;
                }
                self.ensure_thumbs(false)
            }
            Message::ToggleGpu(on) => {
                // The new copy reads the setting at startup, so save it first; undo if it can't start.
                data::save_gpu(on);
                if sys::restart_self() {
                    self.gpu = on;
                    iced::exit()
                } else {
                    data::save_gpu(!on);
                    self.status = Status::Err("Could not restart the app to switch renderer".into());
                    Task::none()
                }
            }
            Message::Resized(size) => {
                self.win_w = size.width;
                self.win_h = size.height;
                self.clamp_scroll();
                self.ensure_thumbs(true)
            }
            Message::Refresh => {
                if self.syncing {
                    return Task::none();
                }
                Task::perform(async { data::scan() }, Message::Scanned)
            }
            Message::CloseRequested(id) => {
                // Keep running in the tray; drop the big preview texture while hidden.
                self.preview = None;
                self.visible = false;
                // A downloaded update waits for this moment: install it while nobody is looking, as
                // soon as the app is idle. If it has to wait, the memory trim below still happens.
                let install = if matches!(self.update, UpdateState::Ready(..)) {
                    Task::done(Message::MaybeInstall)
                } else {
                    Task::none()
                };
                window::set_mode(id, window::Mode::Hidden).chain(install).chain(Task::perform(
                    async {
                        std::thread::sleep(std::time::Duration::from_millis(400));
                        sys::trim_memory();
                    },
                    |_| Message::Trimmed,
                ))
            }
            Message::Trimmed => Task::none(),
            Message::TrayShow => self.show_window(),
            Message::TrayMenu(id) => match id.as_str() {
                "open" => self.show_window(),
                "latest" => match self.all.first().map(|e| e.date.clone()) {
                    Some(date) => self.apply_date(&date),
                    None => Task::none(),
                },
                "quit" => iced::exit(),
                _ => Task::none(),
            },
            Message::SwitchTab(tab) => {
                if self.tab == tab {
                    return Task::none();
                }
                self.tab = tab;
                let keep = self.selected.and_then(|i| self.entries.get(i)).map(|e| e.date.clone());
                self.refilter(keep, true)
            }
            Message::ToggleFavourite(date) => {
                if !self.favourites.remove(&date) {
                    self.favourites.insert(date.clone());
                }
                if let Err(e) = data::save_favourites(&self.favourites) {
                    self.status = Status::Err(format!("Could not save favourites: {e}"));
                }
                if self.tab == Tab::Favourites {
                    let removed_selected = self.selected.and_then(|i| self.entries.get(i)).is_some_and(|e| e.date == date);
                    let keep = self
                        .selected
                        .and_then(|i| {
                            let e = self.entries.get(i)?;
                            if e.date == date {
                                self.entries.get(i + 1).or_else(|| i.checked_sub(1).and_then(|j| self.entries.get(j)))
                            } else {
                                Some(e)
                            }
                        })
                        .map(|e| e.date.clone());
                    if removed_selected {
                        self.status = Status::Idle;
                    }
                    self.refilter(keep, false)
                } else {
                    Task::none()
                }
            }
            Message::ExportFavourites => {
                if self.exporting || self.export_dialog_open || self.moving.is_some() || self.fav_count() == 0 {
                    return Task::none();
                }
                self.export_dialog_open = true;
                self.export_status = None;
                self.clamp_scroll();
                let start = self.pictures_dir.clone();
                Task::perform(
                    async move {
                        rfd::FileDialog::new()
                            .set_title("Export favourites as ZIP")
                            .set_file_name("better-bing-wallpapers-favourites.zip")
                            .add_filter("ZIP archive", &["zip"])
                            .set_directory(&start)
                            .save_file()
                    },
                    Message::ExportPathChosen,
                )
            }
            Message::ExportPathChosen(None) => {
                self.export_dialog_open = false;
                self.maybe_install()
            }
            Message::ExportPathChosen(Some(mut dest)) => {
                self.export_dialog_open = false;
                if dest.extension().is_none() {
                    dest.set_extension("zip");
                }
                let files: Vec<PathBuf> = self
                    .all
                    .iter()
                    .filter(|e| self.is_favourite(e))
                    .map(|e| e.path.clone())
                    .collect();
                if files.is_empty() {
                    self.export_status = Some((false, "No favourite pictures to export.".into()));
                    return self.maybe_install();
                }
                self.exporting = true;
                Task::perform(
                    async move { data::export_favourites_zip(&files, &dest) },
                    Message::ExportDone,
                )
            }
            Message::ExportDone(result) => {
                self.exporting = false;
                self.export_seq += 1;
                let seq = self.export_seq;
                match result {
                    Ok(report) => {
                        let plural = if report.exported == 1 { "" } else { "s" };
                        let msg = if report.missing == 0 {
                            format!("Exported {} favourite{plural} to {}", report.exported, report.dest.display())
                        } else {
                            format!(
                                "Exported {} favourite{plural} ({} missing) to {}",
                                report.exported,
                                report.missing,
                                report.dest.display()
                            )
                        };
                        self.export_status = Some((true, msg));
                        let clear = Task::perform(
                            async {
                                std::thread::sleep(std::time::Duration::from_secs(10));
                            },
                            move |_| Message::ClearExportStatus(seq),
                        );
                        Task::batch([clear, self.maybe_install()])
                    }
                    Err(e) => {
                        self.export_status = Some((false, format!("Export failed: {e}")));
                        self.maybe_install()
                    }
                }
            }
            Message::ClearExportStatus(seq) => {
                if seq == self.export_seq {
                    self.export_status = None;
                    self.clamp_scroll();
                }
                Task::none()
            }
            Message::DismissExportStatus => {
                self.export_seq += 1;
                self.export_status = None;
                self.clamp_scroll();
                Task::none()
            }
        }
    }


    fn view(&self) -> Element<'_, Message> {
        let base = Color::from_rgb8(0x14, 0x16, 0x1b); // the theme background
        let pane_bg = Color { r: base.r + (self.detail_epoch % 2) as f32 / 255.0, ..base };
        let detail = container(self.detail()).width(Length::Fill).height(Length::Fill).style(move |_: &Theme| {
            container::Style { background: Some(Background::Color(pane_bg)), ..Default::default() }
        });
        row![self.sidebar(), detail].into()
    }

    fn bottom_bar_height(&self) -> f32 {
        if self.export_status.is_some() { EXPORT_BAR_H } else { 0.0 }
    }

    /// Height of the scrolling grid viewport (everything below the header and hero card).
    fn viewport_height(&self) -> f32 {
        (self.win_h - SIDEBAR_TOP - self.bottom_bar_height()).max(120.0)
    }

    fn content_height(&self) -> f32 {
        self.entries.len().div_ceil(COLUMNS) as f32 * ROW_STRIDE + GRID_PAD_Y * 2.0
    }

    fn max_scroll(&self) -> f32 {
        (self.content_height() - self.viewport_height()).max(0.0)
    }

    /// Index of the entry that is the current desktop wallpaper, if it is one of ours.
    fn find_current(&self) -> Option<Entry> {
        let cur = sys::current_wallpaper()?;
        let norm = |p: &std::path::Path| p.to_string_lossy().replace('/', "\\").to_lowercase();
        let cur = norm(&cur);
        self.all.iter().find(|e| norm(&e.path) == cur).cloned()
    }

    fn sidebar(&self) -> Element<'_, Message> {
        let fav_count = self.fav_count();
        // While pictures are downloading the subtitle becomes a progress line, with a thin bar below.
        let downloading = self.progress.as_ref().filter(|p| p.total > 0);
        let ready_version = match &self.update {
            UpdateState::Ready(v, _) => Some(v.clone()),
            _ => None,
        };
        let update_button: Element<'_, Message> = if ready_version.is_some() {
            button(text("Update").size(13).color(Color::WHITE))
                .padding([6, 12])
                .style(button::primary)
                .on_press_maybe((!self.busy()).then_some(Message::InstallUpdate))
                .into()
        } else {
            space().width(0).into()
        };
        let subtitle = match downloading {
            _ if self.moving.is_some() => {
                let (done, total) = self.moving.unwrap_or_default();
                if total == 0 {
                    "Finishing an interrupted move...".to_string()
                } else {
                    format!("Moving pictures {done} of {total}")
                }
            }
            Some(p) => format!(
                "Downloading {} of {}  ({:.0}%){}",
                (p.done + 1).min(p.total),
                p.total,
                p.fraction() * 100.0,
                if ready_version.is_some() { ", then update" } else { "" }
            ),
            None if ready_version.is_some() => {
                let v = ready_version.clone().unwrap_or_default();
                if self.moving.is_some() {
                    format!("Version {v} will install when the move finishes")
                } else if self.syncing {
                    format!("Version {v} will install when the download finishes")
                } else if self.busy() {
                    format!("Version {v} will install in a moment")
                } else {
                    format!("Version {v} is ready to install")
                }
            }
            None if self.notice.is_some() => self.notice.clone().unwrap_or_default(),
            None if self.folder_problem.is_some() => "Can't save to the picture folder.".to_string(),
            None if self.sync_failed => "Can't reach Bing. Will retry shortly.".to_string(),
            None if self.tab == Tab::Favourites && self.entries.len() == fav_count => {
                format!("{fav_count} favourite{}", if fav_count == 1 { "" } else { "s" })
            }
            None if self.tab == Tab::Favourites => format!("{} of {fav_count} favourites", self.entries.len()),
            None if self.entries.len() == self.all.len() => format!("{} images", self.all.len()),
            None => format!("{} of {} images", self.entries.len(), self.all.len()),
        };
        // The slot is always reserved, so the header does not jump when a download starts.
        let bar: Element<'_, Message> = match downloading {
            _ if self.moving.is_some() => {
                let (done, total) = self.moving.unwrap_or_default();
                progress_bar(0.0..=1.0, done as f32 / total.max(1) as f32).girth(4).style(progress_bar::primary).into()
            }
            Some(p) => progress_bar(0.0..=1.0, p.fraction()).girth(4).style(progress_bar::primary).into(),
            None => container(space()).height(4).into(),
        };
        let header = column![
            row![
                column![text("Better Bing Wallpaper").size(22), text(subtitle).size(13).color(muted())].spacing(2),
                space().width(Length::Fill),
                // When an update is ready, its button takes the place of Refresh so the title keeps
                // its room; the line under the title names the version.
                if ready_version.is_some() {
                    update_button
                } else {
                    button(text(if self.syncing { "Syncing..." } else { "Refresh" }).size(13))
                        .padding([6, 10])
                        .style(button::secondary)
                        .on_press_maybe((!self.syncing).then_some(Message::Refresh))
                        .into()
                },
                space().width(8),
                button(text("Settings").size(13))
                    .padding([6, 10])
                    .style(if self.settings_open { button::primary } else { button::secondary })
                    .on_press(if self.settings_open { Message::CloseSettings } else { Message::OpenSettings }),
            ]
            .align_y(Alignment::Center),
            bar,
        ]
        .spacing(8);

        let body: Element<'_, Message> = if self.entries.is_empty() {
            let msg = if self.tab == Tab::Favourites {
                if fav_count == 0 {
                    "No favourites yet.\nClick the heart icon on any picture to save it here.".to_string()
                } else {
                    "No favourites match these filters".to_string()
                }
            } else if self.all.is_empty() && self.syncing {
                "Downloading Bing's recent pictures...".to_string()
            } else if self.all.is_empty() && self.folder_problem.is_some() {
                format!(
                    "Can't save pictures in {}.\nCheck that the drive is connected and the folder can be written to,\nor choose another folder in Settings.",
                    self.pictures_dir.display()
                )
            } else if self.all.is_empty() && self.sync_failed {
                "Can't reach Bing. Check your internet connection.\nThe app will try again every few minutes.".to_string()
            } else if self.all.is_empty() {
                "No pictures yet. Use Refresh to download Bing's recent images.".to_string()
            } else {
                "No pictures match these filters".to_string()
            };
            container(text(msg).size(14).color(muted()).align_x(Alignment::Center))
                .padding([0, 12])
                .center(Length::Fill)
                .into()
        } else {
            self.grid()
        };

        let tab_btn = |label: String, active: bool, target: Tab| {
            button(text(label).size(13).color(if active { Color::WHITE } else { Color::from_rgb8(0xe8, 0xea, 0xee) }))
                .padding([5, 12])
                .style(if active { button::primary } else { button::secondary })
                .on_press(Message::SwitchTab(target))
        };
        let mut tabs = row![
            tab_btn(format!("All ({})", self.all.len()), self.tab == Tab::All, Tab::All),
            tab_btn(format!("Favourites ({fav_count})"), self.tab == Tab::Favourites, Tab::Favourites),
            space().width(Length::Fill),
        ]
        .spacing(8)
        .align_y(Alignment::Center);
        if self.tab == Tab::Favourites {
            let can_export = fav_count > 0 && !self.exporting && !self.export_dialog_open && self.moving.is_none();
            tabs = tabs.push(
                button(text(if self.exporting { "Exporting..." } else { "Export ZIP" }).size(13))
                    .padding([5, 12])
                    .style(button::secondary)
                    .on_press_maybe(can_export.then_some(Message::ExportFavourites)),
            );
        }

        // Search, then year / month / day. The three drop-downs are independent and cascading.
        let year_label = self.year.clone().unwrap_or_else(|| ALL_YEARS.to_string());
        let month_label = self
            .month
            .and_then(|m| (m as usize).checked_sub(1))
            .and_then(|i| data::MONTHS.get(i))
            .map_or_else(|| ALL_MONTHS.to_string(), |s| s.to_string());
        let day_label = self.day.map_or_else(|| ALL_DAYS.to_string(), |d| d.to_string());
        let clear: Element<'_, Message> = if self.filters_active() {
            button(text("Clear").size(13))
                .padding([6, 10])
                .style(button::secondary)
                .on_press(Message::ClearFilters)
                .into()
        } else {
            space().width(0).into()
        };
        let filters = column![
            row![
                text_input("Search title, place, photographer", &self.query)
                    .on_input(Message::Query)
                    .size(13)
                    .padding([7, 10])
                    .width(Length::Fill),
                clear,
            ]
            .spacing(8)
            .align_y(Alignment::Center),
            row![
                pick_list(self.years.clone(), Some(year_label), Message::Year)
                    .text_size(13)
                    .padding([6, 8])
                    .width(Length::FillPortion(5)),
                pick_list(self.months.clone(), Some(month_label), Message::Month)
                    .text_size(13)
                    .padding([6, 8])
                    .width(Length::FillPortion(5)),
                pick_list(self.days.clone(), Some(day_label), Message::Day)
                    .text_size(13)
                    .padding([6, 8])
                    .width(Length::FillPortion(4)),
            ]
            .spacing(8),
        ]
        .spacing(8);

        let panel = |theme: &Theme| container::Style {
            background: Some(Background::Color(theme.extended_palette().background.weakest.color)),
            ..Default::default()
        };

        // The software renderer does not clip images that straddle the scroll area's edge, so the
        // header and hero are drawn on top of the grid with an opaque background to hide any
        // overflow. (Rows can only overflow upwards; downwards is the window edge.)
        let top = container(column![
            container(header).height(Length::Fixed(HEADER_H)).padding([0, 18]).align_y(Alignment::Center),
            container(tabs).height(Length::Fixed(TAB_H)).padding([0, 18]).align_y(Alignment::Center),
            container(filters).height(Length::Fixed(FILTER_H)).padding([0, 18]).align_y(Alignment::Center),
            self.hero(),
        ])
        .width(Length::Fill)
        .height(Length::Fixed(SIDEBAR_TOP))
        .style(panel);
        let below = column![space().height(Length::Fixed(SIDEBAR_TOP)), body];

        let mut layers: Vec<Element<'_, Message>> = vec![below.into(), top.into()];
        if let Some((ok, msg)) = &self.export_status {
            let color = if *ok {
                Color::from_rgb8(0x34, 0xd3, 0x99)
            } else {
                Color::from_rgb8(0xf8, 0x71, 0x71)
            };
            let bar = container(
                row![
                    text(msg.clone())
                        .size(12)
                        .color(color)
                        .wrapping(text::Wrapping::WordOrGlyph)
                        .width(Length::Fill),
                    button(text("×").size(13).color(muted()))
                        .padding([2, 6])
                        .style(|_: &Theme, _| button::Style::default())
                        .on_press(Message::DismissExportStatus),
                ]
                .spacing(8)
                .align_y(Alignment::Center),
            )
            .width(Length::Fill)
            .height(Length::Fixed(EXPORT_BAR_H))
            .padding([7, 18])
            .align_y(Alignment::Center)
            .style(|theme: &Theme| container::Style {
                background: Some(Background::Color(theme.extended_palette().background.weakest.color)),
                border: Border {
                    color: Color::from_rgba(1.0, 1.0, 1.0, 0.08),
                    width: 1.0,
                    radius: 0.0.into(),
                },
                ..Default::default()
            });
            layers.push(
                container(bar)
                    .width(Length::Fill)
                    .height(Length::Fill)
                    .align_y(Alignment::End)
                    .into(),
            );
        }

        container(stack(layers))
            .width(Length::Fixed(SIDEBAR_WIDTH))
            .height(Length::Fill)
            .style(panel)
            .into()
    }

    /// The thumbnail grid with our own animated scrolling. Only the rows that are on screen are
    /// built, so scrolling cost does not grow with the size of the collection.
    fn grid(&self) -> Element<'_, Message> {
        let vh = self.viewport_height();
        let n = self.entries.len();
        let first = ((self.scroll - GRID_PAD_Y).max(0.0) / ROW_STRIDE).floor() as usize;
        let visible = (vh / ROW_STRIDE).ceil() as usize + 2;

        let mut rows = column![].spacing(GAP);
        for r in first..first + visible {
            let start = r * COLUMNS;
            if start >= n {
                break;
            }
            let mut line = row![].spacing(GAP);
            for i in start..(start + COLUMNS).min(n) {
                line = line.push(self.thumb_cell(i, &self.entries[i]));
            }
            rows = rows.push(line);
        }
        let y = GRID_PAD_Y + first as f32 * ROW_STRIDE - self.scroll;
        // A scrollable gives us a real clip rectangle. Its content is kept shorter than the
        // viewport, so it never scrolls natively; wheel events fall through to our own easing.
        let content = container(pin(rows).x(GRID_PAD_X).y(y).width(Length::Fill).height(Length::Fill))
            .width(Length::Fill)
            .height(Length::Fixed((vh - 4.0).max(0.0)));
        let viewport = scrollable(content)
            .direction(scrollable::Direction::Vertical(scrollable::Scrollbar::hidden()))
            .width(Length::Fill)
            .height(Length::Fill);

        // Slim scroll indicator.
        let max = self.max_scroll();
        let bar: Element<'_, Message> = if max > 0.0 {
            let content = self.content_height();
            let thumb_h = (vh * vh / content).clamp(32.0, vh);
            let top = (self.scroll / max).clamp(0.0, 1.0) * (vh - thumb_h);
            column![
                space().height(top),
                container(space()).width(4).height(thumb_h).style(|_: &Theme| container::Style {
                    background: Some(Background::Color(Color::from_rgba(1.0, 1.0, 1.0, 0.28))),
                    border: Border { radius: 2.0.into(), ..Default::default() },
                    ..Default::default()
                }),
            ]
            .into()
        } else {
            space().into()
        };

        mouse_area(row![viewport, container(bar).width(Length::Fixed(SCROLLBAR_W)).padding([0, 3])])
            .on_scroll(Message::Wheel)
            .into()
    }

    /// Hero card for the wallpaper that is currently set, with its details.
    fn hero(&self) -> Element<'_, Message> {
        let inner: Element<'_, Message> = match self.current.as_ref() {
            Some(e) => {
                let picture: Element<'_, Message> = match self.thumbs.get(&e.key()).cloned() {
                    Some(h) => image(h)
                        .width(Length::Fixed(128.0))
                        .height(Length::Fixed(72.0))
                        .content_fit(ContentFit::Contain)
                        .into(),
                    None => container(space()).width(128).height(72).into(),
                };
                let (title, place, credit) = match &e.meta {
                    Some(m) => (m.title.clone(), m.place.clone(), m.credit.clone()),
                    None => (pretty_date(&e.date, true), String::new(), String::new()),
                };
                // The text column is about 270 px wide. The place wraps onto a second line instead of
                // being cut off; the title and photographer stay on one line and end in "..." if long.
                let one_line = |s: String, size: u32, c: Option<Color>| {
                    let t = text(ellipsize(&s, if size > 14 { 30 } else { 42 })).size(size).wrapping(text::Wrapping::None);
                    match c {
                        Some(c) => t.color(c),
                        None => t,
                    }
                };
                let texts = column![
                    text("CURRENT WALLPAPER").size(11).color(ORANGE),
                    one_line(title, 16, None),
                    text(place).size(12).color(muted()),
                    one_line(credit, 12, Some(muted())),
                ]
                .spacing(3);
                button(
                    row![picture, container(texts).width(Length::Fill).height(Length::Fill).clip(true)]
                        .spacing(12)
                        .align_y(Alignment::Center),
                )
                .width(Length::Fill)
                .height(Length::Fixed(HERO_H))
                .padding(10)
                .on_press(Message::SelectCurrent)
                .style(|_: &Theme, status| {
                    let hovered = matches!(status, button::Status::Hovered | button::Status::Pressed);
                    button::Style {
                        background: Some(Background::Color(Color { a: if hovered { 0.17 } else { 0.10 }, ..ORANGE })),
                        text_color: Color::WHITE,
                        border: Border { color: ORANGE, width: 1.5, radius: 12.0.into() },
                        ..Default::default()
                    }
                })
                .into()
            }
            None => container(
                text(if self.all.is_empty() {
                    "Your current wallpaper will show here"
                } else {
                    "The current wallpaper is not one of these images"
                })
                .size(12)
                .color(muted()),
            )
                .center(Length::Fill)
                .into(),
        };
        container(inner)
            .height(Length::Fixed(HERO_H + HERO_GAP))
            .padding(iced::Padding { top: 0.0, right: 14.0, bottom: HERO_GAP, left: 14.0 })
            .into()
    }

    fn thumb_cell<'a>(&'a self, i: usize, entry: &'a Entry) -> Element<'a, Message> {
        let selected = self.selected == Some(i);
        let current = self.is_current(entry);
        let (iw, ih) = (CELL_W - 12.0, ((CELL_W - 12.0) * 9.0 / 16.0).round());

        let picture: Element<'a, Message> = match self.thumbs.get(&entry.key()) {
            Some(handle) => image(handle.clone())
                .width(Length::Fixed(iw))
                .height(Length::Fixed(ih))
                .content_fit(ContentFit::Contain)
                .into(),
            None => container(if self.failed_thumbs.contains(&entry.key()) {
                // A missing or damaged file: say so instead of waiting forever.
                Element::from(text("Can't open").size(11).color(muted()))
            } else {
                Element::from(space())
            })
                .center_x(Length::Fixed(iw))
                .center_y(Length::Fixed(ih))
                .style(|_: &Theme| container::Style {
                    background: Some(Background::Color(Color::from_rgba(1.0, 1.0, 1.0, 0.06))),
                    border: Border { radius: 6.0.into(), ..Default::default() },
                    ..Default::default()
                })
                .into(),
        };

        let label = text(pretty_date(&entry.date, true)).size(12).color(if current {
            ORANGE
        } else if selected {
            Color::WHITE
        } else {
            muted()
        });

        let cell_btn = button(column![picture, label].spacing(5).align_x(Alignment::Center))
            .width(Length::Fixed(CELL_W))
            .height(Length::Fixed(CELL_H))
            .padding(6)
            .on_press(Message::Select(i))
            .style(move |theme: &Theme, status| {
                let p = theme.extended_palette();
                let hovered = matches!(status, button::Status::Hovered | button::Status::Pressed);
                button::Style {
                    background: Some(Background::Color(if selected {
                        Color { a: 0.18, ..p.primary.base.color }
                    } else if hovered {
                        Color::from_rgba(1.0, 1.0, 1.0, 0.07)
                    } else {
                        Color::TRANSPARENT
                    })),
                    text_color: p.background.base.text,
                    // Orange marks the wallpaper that is set; blue marks the selection.
                    border: Border {
                        color: if current {
                            ORANGE
                        } else if selected {
                            p.primary.base.color
                        } else {
                            Color::TRANSPARENT
                        },
                        width: 2.0,
                        radius: 10.0.into(),
                    },
                    ..Default::default()
                }
            });

        let heart = container(self.heart_button(entry.date.clone(), self.is_favourite(entry), 18.0))
            .width(Length::Fixed(CELL_W))
            .height(Length::Fixed(CELL_H))
            .padding(iced::Padding { top: 8.0, right: 8.0, bottom: 0.0, left: 0.0 })
            .align_x(Alignment::End)
            .align_y(Alignment::Start);

        stack![cell_btn, heart].into()
    }

    /// The Settings page, shown in the right-hand pane.
    fn settings_view(&self) -> Element<'_, Message> {
        let heading = |s: &'static str| text(s).size(11).color(muted());
        let small = |s: String| text(s).size(12).color(muted());
        let secondary = |label: &'static str, msg: Option<Message>| {
            button(text(label).size(13)).padding([6, 12]).style(button::secondary).on_press_maybe(msg)
        };
        let busy = self.moving.is_some() || self.syncing || self.exporting || self.export_dialog_open;

        let pictures = column![
            heading("PICTURE FOLDER"),
            row![
                text(self.pictures_dir.display().to_string()).size(14).width(Length::Fill),
                secondary("Change...", (!busy).then_some(Message::ChoosePicturesDir)),
            ]
            .spacing(12)
            .align_y(Alignment::Center),
            small(match self.moving {
                Some((_, 0)) => "Finishing an interrupted move...".to_string(),
                Some((done, total)) => format!("Moving pictures: {done} of {total}"),
                None if self.syncing => "Wait for the download to finish before changing the folder.".to_string(),
                None if self.exporting || self.export_dialog_open => {
                    "Wait for the favourites export to finish before changing the folder.".to_string()
                }
                None => format!(
                    "{} pictures. When you change the folder you can move them there or leave them where they are.",
                    self.all.len()
                ),
            }),
        ]
        .spacing(6);

        let cache = column![
            heading("THUMBNAIL CACHE"),
            row![
                text(self.cache_dir.display().to_string()).size(14).width(Length::Fill),
                secondary("Change...", Some(Message::ChooseCacheDir)),
                secondary("Clear cache", Some(Message::ClearCache)),
            ]
            .spacing(12)
            .align_y(Alignment::Center),
            small(match self.cache_bytes {
                Some(bytes) => format!(
                    "{} used. Thumbnails and previews are made again when needed. Only the app's own files here are ever deleted.",
                    human_bytes(bytes)
                ),
                None => "Measuring...".to_string(),
            }),
        ]
        .spacing(6);

        let switch = |label: &'static str, about: String, on: bool, msg: fn(bool) -> Message| {
            row![
                column![text(label).size(14), small(about)].spacing(2).width(Length::Fill),
                toggler(on).size(18).on_toggle(msg),
            ]
            .spacing(16)
            .align_y(Alignment::Center)
        };
        let auto_update_about = if update::can_self_update() {
            "Checks GitHub once a day for a newer version and installs it if its SHA-256 matches the one GitHub publishes.".to_string()
        } else {
            "This is a developer build inside a Cargo target folder, so it never replaces itself.".to_string()
        };
        let switches = column![
            switch(
                "Start with Windows",
                "Starts hidden in the tray when you sign in, so each day's picture is downloaded and applied.".to_string(),
                self.autostart,
                Message::ToggleAutostart,
            ),
            switch("Auto-update", auto_update_about, self.auto_update, Message::ToggleAutoUpdate),
            switch(
                "GPU rendering",
                "Smoother scrolling, but more memory while the window is open. Restarts the app.".to_string(),
                self.gpu,
                Message::ToggleGpu,
            ),
        ]
        .spacing(16);

        let done = button(text("Done").size(14).color(Color::WHITE))
            .padding([8, 18])
            .style(button::primary)
            .on_press(Message::CloseSettings);

        scrollable(
            column![
                row![text("Settings").size(26), space().width(Length::Fill), done].align_y(Alignment::Center),
                // Errors from the actions on this page (a refused folder, a failed move) show here,
                // since the usual status line is hidden while Settings is open.
                match &self.status {
                    Status::Err(e) => Element::from(text(e.clone()).size(13).color(Color::from_rgb8(0xf8, 0x71, 0x71))),
                    _ => Element::from(space().height(0)),
                },
                pictures,
                cache,
                switches,
                small(format!("Better Bing Wallpaper {}", update::current_version())),
            ]
            .spacing(28)
            .padding(32)
            .width(Length::Fill),
        )
        .height(Length::Fill)
        .into()
    }

    /// Shows a short message in the sidebar header for a few seconds.
    fn notify(&mut self, message: String) -> Task<Message> {
        self.notice_seq += 1;
        let id = self.notice_seq;
        self.notice = Some(message);
        Task::perform(
            async {
                std::thread::sleep(std::time::Duration::from_secs(6));
            },
            move |_| Message::ClearNotice(id),
        )
    }

    fn detail(&self) -> Element<'_, Message> {
        if self.settings_open {
            return self.settings_view();
        }
        let Some(entry) = self.selected.and_then(|i| self.entries.get(i)) else {
            // Settings stay reachable even before there is any picture to show.
            return container(
                column![
                    text("Select a picture").size(16).color(muted()),
                ]
                .spacing(16)
                .align_x(Alignment::Center),
            )
            .center(Length::Fill)
            .into();
        };

        // Large preview (falls back to the thumbnail while the preview is being generated).
        let key = entry.key();
        let handle = match &self.preview {
            Some((pk, h)) if *pk == key => Some(h.clone()),
            _ => self.thumbs.get(&key).cloned(),
        };
        let avail_w = (self.win_w - SIDEBAR_WIDTH - 48.0).max(200.0);
        let avail_h = (self.win_h - 310.0).max(160.0);
        let preview_w = avail_w.min(avail_h * 16.0 / 9.0);
        let preview_h = preview_w * 9.0 / 16.0;
        let heart_overlay = container(self.heart_button(entry.date.clone(), self.is_favourite(entry), 28.0))
            .width(Length::Fixed(preview_w))
            .height(Length::Fixed(preview_h))
            .padding(14)
            .align_x(Alignment::End)
            .align_y(Alignment::Start);
        let preview: Element<'_, Message> = match handle {
            Some(h) => container(stack![
                image(h)
                    .content_fit(ContentFit::Contain)
                    .border_radius(14)
                    .width(Length::Fixed(preview_w))
                    .height(Length::Fixed(preview_h)),
                heart_overlay,
            ])
            .width(Length::Fill)
            .height(Length::Fill)
            .center(Length::Fill)
            .into(),
            None if self.preview_failed.as_deref() == Some(key.as_str()) || self.failed_thumbs.contains(&key) => {
                container(
                    column![
                        text("Can't open this picture").size(16).color(muted()),
                        text(entry.path.display().to_string()).size(12).color(muted()),
                    ]
                    .spacing(6)
                    .align_x(Alignment::Center),
                )
                .center(Length::Fill)
                .into()
            }
            None => container(text("Loading...").color(muted())).center(Length::Fill).into(),
        };

        let info: Element<'_, Message> = match &entry.meta {
            Some(m) => {
                // Fixed shares of the width, so a long place name wraps inside its own column
                // instead of pushing the photographer off the edge (and the photographer column
                // stays in the same spot from one picture to the next).
                let mut fields = row![].spacing(40);
                if !m.place.is_empty() {
                    fields = fields.push(field("LOCATION", &m.place, 3));
                }
                if !m.credit.is_empty() {
                    fields = fields.push(field("PHOTOGRAPHER", &m.credit, 2));
                }
                column![text(m.title.clone()).size(26), fields]
                    .spacing(14)
                    .into()
            }
            None => column![
                text(pretty_date(&entry.date, true)).size(26),
                text(if self.syncing {
                    "Looking up details..."
                } else {
                    "No location or photographer on record. Bing only keeps the last 15 days, so the details \
                     of older pictures can no longer be looked up."
                })
                .size(13)
                .color(muted()),
            ]
            .spacing(10)
            .into(),
        };

        let status: Element<'_, Message> = match &self.status {
            Status::Idle => text(format!("{} - {}", pretty_date(&entry.date, true), file_name(entry)))
                .size(12)
                .color(muted())
                .into(),
            Status::Ok(s) => text(s.clone()).size(13).color(Color::from_rgb8(0x34, 0xd3, 0x99)).into(),
            Status::Err(s) => text(s.clone()).size(13).color(Color::from_rgb8(0xf8, 0x71, 0x71)).into(),
        };

        let is_current = self.selected.and_then(|i| self.entries.get(i)).is_some_and(|e| self.is_current(e));
        let set = button(
            text(if is_current { "Current wallpaper" } else { "Set as wallpaper" })
                .size(16)
                .color(Color::WHITE)
                .width(Length::Fill)
                .align_x(Alignment::Center),
        )
        .width(Length::Fill)
        .padding(14)
        .style(if is_current { button::secondary } else { button::primary })
        .on_press_maybe((!is_current).then_some(Message::SetWallpaper));

        let footer = status;

        column![
            preview,
            container(info).padding([6, 4]),
            footer,
            set,
        ]
        .spacing(14)
        .padding(24)
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
    }
}

fn field<'a>(label: &'a str, value: &str, share: u16) -> Element<'a, Message> {
    column![
        text(label).size(11).color(muted()),
        text(value.to_string()).size(16),
    ]
    .spacing(4)
    .width(Length::FillPortion(share))
    .into()
}

fn file_name(e: &Entry) -> String {
    e.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}


/// Wakes the app every 10 minutes; `AutoSync` then decides whether a check is actually due (every
/// 2 hours, or sooner after a failure). This keeps the daily wallpaper working while the app sits in the tray, so the
/// daily wallpaper no longer depends on an external scheduled script.
fn ticker() -> impl iced::futures::Stream<Item = Message> {
    iced::stream::channel(1, |mut out: iced::futures::channel::mpsc::Sender<Message>| async move {
        let (tx, mut rx) = iced::futures::channel::mpsc::unbounded::<Message>();
        std::thread::spawn(move || {
            loop {
                std::thread::sleep(std::time::Duration::from_secs(10 * 60));
                if tx.unbounded_send(Message::AutoSync).is_err() {
                    break;
                }
            }
        });
        while let Some(msg) = rx.next().await {
            let _ = out.send(msg).await;
        }
    })
}

/// True when every search word appears in the picture's date, title, place or photographer.
fn matches_query(e: &Entry, words: &[&str]) -> bool {
    let mut haystack = format!("{} {}", e.date, pretty_date(&e.date, true));
    if let Some(m) = &e.meta {
        haystack.push(' ');
        haystack.push_str(&m.title);
        haystack.push(' ');
        haystack.push_str(&m.place);
        haystack.push(' ');
        haystack.push_str(&m.credit);
    }
    let haystack = haystack.to_lowercase();
    words.iter().all(|w| haystack.contains(w))
}

/// (year, month 1-12, day-of-month) of a `YYYY-MM-DD` date (checked when files are scanned).
fn date_parts(date: &str) -> (&str, u32, u32) {
    (&date[..4], date[5..7].parse().unwrap_or(0), date[8..10].parse().unwrap_or(0))
}
/// Cuts `s` to at most `max` characters, ending in "..." when it had to be shortened.
fn ellipsize(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        let mut out: String = s.chars().take(max.saturating_sub(3)).collect();
        out.push_str("...");
        out
    }
}

/// Runs a sync on its own thread and streams `SyncProgress` messages, then `Synced` with the result.
fn sync_stream() -> impl iced::futures::Stream<Item = Message> {
    iced::stream::channel(32, |mut out: iced::futures::channel::mpsc::Sender<Message>| async move {
        let (tx, mut rx) = iced::futures::channel::mpsc::unbounded::<Message>();
        std::thread::spawn(move || {
            let result = data::sync(&|p| {
                let _ = tx.unbounded_send(Message::SyncProgress(p));
            });
            let _ = tx.unbounded_send(Message::Synced(result));
        });
        while let Some(message) = rx.next().await {
            let _ = out.send(message).await;
        }
    })
}

/// Moves the pictures on their own thread, streaming `MoveProgress` and then `MoveDone`.
fn move_stream(from: PathBuf, to: PathBuf) -> impl iced::futures::Stream<Item = Message> {
    iced::stream::channel(32, |mut out: iced::futures::channel::mpsc::Sender<Message>| async move {
        let (tx, mut rx) = iced::futures::channel::mpsc::unbounded::<Message>();
        std::thread::spawn(move || {
            let result = data::move_pictures(&from, &to, &|done, total| {
                let _ = tx.unbounded_send(Message::MoveProgress(done, total));
            });
            let old_there = from.is_dir();
            let _ = tx.unbounded_send(Message::MoveDone(from, to, old_there, result));
        });
        while let Some(message) = rx.next().await {
            let _ = out.send(message).await;
        }
    })
}

/// True when two paths name the same folder (Windows paths ignore case).
fn same_folder(a: &std::path::Path, b: &std::path::Path) -> bool {
    let norm = |p: &std::path::Path| p.to_string_lossy().trim_end_matches(['\\', '/']).to_lowercase();
    norm(a) == norm(b)
}

fn human_bytes(bytes: u64) -> String {
    match bytes {
        b if b >= 1 << 30 => format!("{:.1} GB", b as f64 / (1u64 << 30) as f64),
        b if b >= 1 << 20 => format!("{:.1} MB", b as f64 / (1u64 << 20) as f64),
        b => format!("{} KB", b / 1024),
    }
}
