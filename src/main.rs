#![windows_subsystem = "windows"]

mod data;
mod sys;

use std::{collections::HashMap, path::PathBuf};

use data::{Entry, Kind, pretty_date};
use iced::{
    Alignment, Background, Border, Color, ContentFit, Element, Length, Size, Subscription, Task, Theme,
    futures::{SinkExt, StreamExt},
    mouse,
    widget::{button, column, container, image, mouse_area, pick_list, pin, progress_bar, row, scrollable, space, stack, text, text_input, toggler, tooltip},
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
const HERO_H: f32 = 112.0;
const HERO_GAP: f32 = 12.0;
const FILTER_H: f32 = 96.0;
const SIDEBAR_TOP: f32 = HEADER_H + FILTER_H + HERO_H + HERO_GAP;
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
    Thumb(u64, String, Option<image::Handle>),
    PreviewReady(String, Option<PathBuf>),
    Select(usize),
    SetWallpaper,
    WallpaperSet(Result<String, String>),
    Refresh,
    ToggleGpu(bool),
    ToggleAutostart(bool),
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
}

#[derive(Debug, Clone, Copy)]
enum Nav {
    PageUp,
    PageDown,
    Home,
    End,
}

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
    /// Started hidden in the tray: nothing is loaded for display until the window is first opened.
    hidden: bool,
    last_sync_ok: Option<std::time::SystemTime>,
    sync_failed: bool,
    loading: std::collections::HashSet<String>,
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
    win_h: f32,
    gpu: bool,
    win: Option<window::Id>,
    _tray: Option<TrayIcon>,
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
        let app = App {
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
            hidden: std::env::args().any(|a| a == "--background"),
            last_sync_ok: None,
            sync_failed: false,
            loading: Default::default(),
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
            win_h: 720.0,
            gpu: data::load_gpu(),
            win: None,
            _tray: build_tray(),
        };
        let task = Task::batch([
            window::oldest().map(Message::WinId),
            Task::perform(async { data::scan() }, Message::Scanned),
            Task::perform(async { data::prune_cache() }, |_| Message::Trimmed),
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
                    return None;
                }
                data::cached(&path, Kind::Preview)
            },
            move |p| Message::PreviewReady(key, p),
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
        for e in &self.all {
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
        let max = self.max_scroll();
        self.scroll = self.scroll.clamp(0.0, max);
        self.scroll_target = self.scroll_target.clamp(0.0, max);

        // Queued jobs carry row numbers from the old list; start over so they are re-ranked.
        data::clear_queue();
        self.loading.clear();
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
            if self.thumbs.contains_key(&key) || self.loading.contains(&key) || !seen.insert(key.clone()) {
                continue;
            }
            requests.push((key, e.path.clone(), row, pin));
        }
        let generation = self.generation;
        let mut tasks = Vec::new();
        for (key, path, row, pin) in requests {
            self.loading.insert(key.clone());
            tasks.push(Task::perform(data::request_thumb(path, row, pin), move |px| {
                // Pixels were decoded on a worker thread; wrapping them is free.
                Message::Thumb(generation, key, px.map(|(w, h, p)| image::Handle::from_rgba(w, h, p)))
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

    fn sync_task(&mut self) -> Task<Message> {
        self.syncing = true;
        self.progress = None;
        Task::run(sync_stream(), |message| message)
    }

    fn show_window(&mut self) -> Task<Message> {
        let Some(id) = self.win else { return Task::none() };
        // The wallpaper may have been changed outside the app while we were in the tray.
        self.current = self.find_current();
        // First time the window is shown after a hidden start: load what it displays now.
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
        let (path, date) = (e.path.clone(), e.date.clone());
        Task::perform(
            async move { sys::set_wallpaper(&path).map(|_| date) },
            Message::WallpaperSet,
        )
    }

    /// Applies the picture of the given date, whether or not the filters currently show it.
    fn apply_date(&mut self, date: &str) -> Task<Message> {
        let Some(e) = self.all.iter().find(|e| e.date == date) else { return Task::none() };
        let (path, date) = (e.path.clone(), e.date.clone());
        Task::perform(async move { sys::set_wallpaper(&path).map(|_| date) }, Message::WallpaperSet)
    }

    fn update(&mut self, message: Message) -> Task<Message> {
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
                // The wallpaper may be hidden by the filters; if so, clear them first.
                let task = if self.entries.iter().any(|e| e.date == date) {
                    self.selected = self.entries.iter().position(|e| e.date == date);
                    self.status = Status::Idle;
                    self.selected.map_or_else(Task::none, |i| self.preview_task(i))
                } else {
                    self.query.clear();
                    self.year = None;
                    self.month = None;
                    self.day = None;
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
                // Cheap date check against Bing; downloads missed days only when needed.
                let sync = if self.syncing { Task::none() } else { self.sync_task() };
                Task::batch([load, sync])
            }
            Message::AutoSync => {
                // The ticker fires every 10 minutes. Sync when the last good check is over 2 hours
                // old (wall clock, so time spent asleep counts) or the last attempt failed, e.g.
                // because the network was not up yet after waking.
                let due = self.sync_failed
                    || self.last_sync_ok.is_none_or(|t| t.elapsed().map_or(true, |d| d.as_secs() >= 2 * 60 * 60));
                if self.syncing || !due {
                    Task::none()
                } else {
                    self.sync_task()
                }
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
                Task::batch([load, apply])
            }
            Message::Synced(result) => {
                self.syncing = false;
                self.progress = None;
                self.sync_failed = result.as_ref().map_or(true, |r| r.failed > 0);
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
                    _ => Task::none(),
                }
            }
            Message::ClearNotice(id) => {
                if id == self.notice_seq {
                    self.notice = None;
                }
                Task::none()
            }
            Message::Thumb(generation, key, handle) => {
                // A reply from before the list last changed must not clear the "in flight" mark
                // of a newer request for the same picture.
                if generation == self.generation {
                    self.loading.remove(&key);
                }
                if let Some(h) = handle {
                    self.thumbs.insert(key, h);
                }
                // Drops anything that finished after the user had already scrolled away.
                self.ensure_thumbs(true)
            }
            Message::PreviewReady(key, path) => {
                // `None` means the job was skipped for a newer one; never let it clear a good preview.
                if let Some(p) = path
                    && self.selected_key().as_deref() == Some(key.as_str())
                {
                    self.preview = Some((key, image::Handle::from_path(p)));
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
                self.status = match result {
                    Ok(date) => {
                        self.current = self.all.iter().find(|e| e.date == date).cloned();
                        Status::Ok(format!("Wallpaper set to {}", pretty_date(&date, true)))
                    }
                    Err(e) => Status::Err(e),
                };
                Task::none()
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
                self.win_h = size.height;
                let max = self.max_scroll();
                self.scroll = self.scroll.clamp(0.0, max);
                self.scroll_target = self.scroll_target.clamp(0.0, max);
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
                window::set_mode(id, window::Mode::Hidden).chain(Task::perform(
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
        }
    }


    fn view(&self) -> Element<'_, Message> {
        row![self.sidebar(), self.detail()].into()
    }

    /// Height of the scrolling grid viewport (everything below the header and hero card).
    fn viewport_height(&self) -> f32 {
        (self.win_h - SIDEBAR_TOP).max(120.0)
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
        // While pictures are downloading the subtitle becomes a progress line, with a thin bar below.
        let downloading = self.progress.as_ref().filter(|p| p.total > 0);
        let subtitle = match downloading {
            Some(p) => format!(
                "Downloading {} of {}  ({:.0}%)",
                (p.done + 1).min(p.total),
                p.total,
                p.fraction() * 100.0
            ),
            None if self.notice.is_some() => self.notice.clone().unwrap_or_default(),
            None if self.sync_failed => "Can't reach Bing. Will retry shortly.".to_string(),
            None if self.entries.len() == self.all.len() => format!("{} images", self.all.len()),
            None => format!("{} of {} images", self.entries.len(), self.all.len()),
        };
        // The slot is always reserved, so the header does not jump when a download starts.
        let bar: Element<'_, Message> = match downloading {
            Some(p) => progress_bar(0.0..=1.0, p.fraction()).girth(4).style(progress_bar::primary).into(),
            None => container(space()).height(4).into(),
        };
        let header = column![
            row![
                column![text("Better Bing Wallpaper").size(22), text(subtitle).size(13).color(muted())].spacing(2),
                space().width(Length::Fill),
                button(text(if self.syncing { "Syncing..." } else { "Refresh" }).size(13))
                    .padding([6, 12])
                    .style(button::secondary)
                    .on_press_maybe((!self.syncing).then_some(Message::Refresh)),
            ]
            .align_y(Alignment::Center),
            bar,
        ]
        .spacing(8);

        let body: Element<'_, Message> = if self.entries.is_empty() {
            let msg = if self.all.is_empty() && self.syncing {
                "Downloading Bing's recent pictures..."
            } else if self.all.is_empty() && self.sync_failed {
                "Can't reach Bing. Check your internet connection.\nThe app will try again every few minutes."
            } else if self.all.is_empty() {
                "No pictures yet. Use Refresh to download Bing's recent images."
            } else {
                "No pictures match these filters"
            };
            container(text(msg).size(14).color(muted()))
                .center(Length::Fill)
                .into()
        } else {
            self.grid()
        };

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
            container(filters).height(Length::Fixed(FILTER_H)).padding([0, 18]).align_y(Alignment::Center),
            self.hero(),
        ])
        .width(Length::Fill)
        .height(Length::Fixed(SIDEBAR_TOP))
        .style(panel);
        let below = column![space().height(Length::Fixed(SIDEBAR_TOP)), body];

        container(stack![below, top])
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
            None => container(space())
                .width(Length::Fixed(iw))
                .height(Length::Fixed(ih))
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

        button(column![picture, label].spacing(5).align_x(Alignment::Center))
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
            })
            .into()
    }

    fn detail(&self) -> Element<'_, Message> {
        let Some(entry) = self.selected.and_then(|i| self.entries.get(i)) else {
            return container(text("Select a picture").size(16).color(muted()))
                .center(Length::Fill)
                .into();
        };

        // Large preview (falls back to the thumbnail while the preview is being generated).
        let key = entry.key();
        let handle = match &self.preview {
            Some((pk, h)) if *pk == key => Some(h.clone()),
            _ => self.thumbs.get(&key).cloned(),
        };
        let preview: Element<'_, Message> = match handle {
            Some(h) => container(
                image(h)
                    .content_fit(ContentFit::Contain)
                    .border_radius(14)
                    .width(Length::Fill)
                    .height(Length::Fill),
            )
            .center(Length::Fill)
            .into(),
            None => container(text("Loading...").color(muted())).center(Length::Fill).into(),
        };

        let info: Element<'_, Message> = match &entry.meta {
            Some(m) => {
                let mut fields = row![].spacing(40);
                if !m.place.is_empty() {
                    fields = fields.push(field("LOCATION", &m.place));
                }
                if !m.credit.is_empty() {
                    fields = fields.push(field("PHOTOGRAPHER", &m.credit));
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
                    "No location or photographer on record. Bing only publishes about two weeks of history; \
                     images downloaded by the updated script keep their details."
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

        let tip = |s: &'static str| {
            container(text(s).size(12)).padding(8).max_width(260).style(container::rounded_box)
        };
        let toggles = row![
            tooltip(
                toggler(self.autostart)
                    .label("Start with Windows")
                    .text_size(12)
                    .size(16)
                    .spacing(6)
                    .on_toggle(Message::ToggleAutostart),
                tip("Starts the app hidden in the tray when you sign in, so each day's picture is downloaded and applied automatically."),
                tooltip::Position::Top,
            ),
            tooltip(
                toggler(self.gpu).label("GPU").text_size(12).size(16).spacing(6).on_toggle(Message::ToggleGpu),
                tip("GPU rendering: smoother scrolling, but uses more memory while the window is open. Restarts the app."),
                tooltip::Position::Top,
            ),
        ]
        .spacing(16)
        .align_y(Alignment::Center);
        let footer = row![status, space().width(Length::Fill), toggles].align_y(Alignment::Center);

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

fn field<'a>(label: &'a str, value: &str) -> Element<'a, Message> {
    column![
        text(label).size(11).color(muted()),
        text(value.to_string()).size(16),
    ]
    .spacing(4)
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

#[cfg(test)]
mod bench {
    use super::*;
    use std::time::Instant;

    fn library(n: usize) -> Vec<Entry> {
        let places = ["Isle of Skye, Scotland", "Queen Maud Land, Antarctica", "Bryce Canyon National Park, Utah", "Old town and Vltava River, Prague, Czechia", "Lake Powell, Utah"];
        let credits = ["Matt Anderson Photography/Getty Images", "Stefan Christmann/Nature Picture Library", "Jeff Foott/Minden", "Roberto Moiola/Sysaworld/Getty Images"];
        (0..n)
            .map(|i| {
                let day = chrono_like(i);
                Entry {
                    date: day,
                    path: PathBuf::from(format!("bing_{i}.jpg")),
                    meta: Some(data::Meta {
                        title: format!("A fairly typical Bing headline number {i}"),
                        place: places[i % places.len()].to_string(),
                        credit: credits[i % credits.len()].to_string(),
                    }),
                    len: 3_600_000 + i as u64,
                }
            })
            .collect()
    }

    /// i-th day counting backwards from 2026-12-02, without a date library.
    fn chrono_like(i: usize) -> String {
        let (mut y, mut m, mut d) = (2026i32, 12u32, 2u32);
        for _ in 0..i {
            if d > 1 {
                d -= 1;
            } else {
                if m == 1 {
                    m = 12;
                    y -= 1;
                } else {
                    m -= 1;
                }
                d = 28; // good enough for a benchmark
            }
        }
        format!("{y:04}-{m:02}-{d:02}")
    }

    /// `cargo test --release bench_search -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn bench_search() {
        for n in [3_650usize, 36_500] {
            let (mut app, _task) = App::new();
            app.all = library(n);
            let _ = app.refilter(None, true);
            println!("--- {n} pictures ---");
            for (label, query, year, month, day) in [
                ("search 'scotland' (20% match)", "scotland", None, None, None),
                ("search 'a' (matches nearly all)", "a", None, None, None),
                ("search 'zzzz' (no match)", "zzzz", None, None, None),
                ("search 'getty images utah' (3 words)", "getty images utah", None, None, None),
                ("no search, year = 2020", "", Some("2020".to_string()), None, None),
                ("no search, day = 15", "", None, None, Some(15u32)),
            ] {
                app.query = query.to_string();
                app.year = year;
                app.month = month;
                app.day = day;
                let mut times = Vec::new();
                for _ in 0..15 {
                    let t = Instant::now();
                    let _ = app.refilter(None, true);
                    times.push(t.elapsed().as_secs_f64() * 1000.0);
                }
                times.sort_by(|a, b| a.partial_cmp(b).unwrap());
                println!("{label:<40} -> {:>6} shown, median {:>7.2} ms", app.entries.len(), times[times.len() / 2]);
            }
            app.query.clear();
            app.year = None;
            app.month = None;
            app.day = None;
            let t = Instant::now();
            for _ in 0..15 {
                app.rebuild_options();
            }
            println!("{:<40} -> median {:>7.2} ms", "(of which: rebuild_options only)", t.elapsed().as_secs_f64() * 1000.0 / 15.0);
        }
    }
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
