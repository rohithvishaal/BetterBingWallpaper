//! Wallpaper discovery, Bing metadata sync and thumbnail cache.

use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
    sync::{
        Condvar, Mutex, OnceLock,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::Duration,
};

#[derive(Clone, Debug)]
pub struct Meta {
    pub title: String,
    pub place: String,
    pub credit: String,
}

#[derive(Clone, Debug)]
pub struct Entry {
    /// `YYYY-MM-DD`, taken from the file name `bing_YYYY-MM-DD.jpg`.
    pub date: String,
    pub path: PathBuf,
    pub meta: Option<Meta>,
    /// File size in bytes. Together with the date it identifies the picture even if a file is replaced.
    pub len: u64,
}

#[derive(Clone, Copy)]
pub enum Kind {
    Thumb,
    Preview,
}


/// Splits Bing's copyright string, e.g.
/// `Emperor penguins, Antarctica (© Stefan Christmann/Nature Picture Library)`
/// into (`Emperor penguins, Antarctica`, `Stefan Christmann/Nature Picture Library`).
pub fn parse_copyright(c: &str) -> (String, String) {
    let c = c.trim();
    let split = c.find("(©").or_else(|| c.rfind('('));
    if let Some(i) = split {
        let place = c[..i].trim();
        let inner = c[i + 1..].trim().trim_end_matches(')').trim();
        let credit = inner.trim_start_matches('©').trim();
        if !place.is_empty() {
            return (place.to_string(), credit.to_string());
        }
    }
    (c.to_string(), String::new())
}

fn read_meta(path: &Path) -> Option<Meta> {
    let text = fs::read_to_string(path).ok()?;
    let v: serde_json::Value = serde_json::from_str(&text).ok()?;
    let title = v["title"].as_str().unwrap_or("").trim().to_string();
    let (place, credit) = parse_copyright(v["copyright"].as_str().unwrap_or(""));
    if title.is_empty() && place.is_empty() {
        return None;
    }
    Some(Meta { title, place, credit })
}

/// Lists `bing_*.jpg` files, newest first, with sidecar metadata when present.
pub fn scan() -> Vec<Entry> {
    let mut out = Vec::new();
    if let Ok(rd) = fs::read_dir(wall_dir()) {
        for e in rd.flatten() {
            let path = e.path();
            let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            let Some(date) = name.strip_prefix("bing_").and_then(|s| s.strip_suffix(".jpg")) else {
                continue;
            };
            // Strictly YYYY-MM-DD, so the date parts can be sliced safely everywhere.
            if !is_date(date) {
                continue;
            }
            let meta = read_meta(&path.with_extension("json"));
            let len = e.metadata().map(|m| m.len()).unwrap_or(0);
            out.push(Entry { date: date.to_string(), path, meta, len });
        }
    }
    out.sort_by(|a, b| b.date.cmp(&a.date));
    out
}

fn agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(20)))
        .build()
        .into()
}
#[derive(Clone, Debug, Default)]
pub struct SyncReport {
    /// Details files written for images we already had.
    pub sidecars: usize,
    /// Missed days downloaded.
    pub downloaded: usize,
    /// Pictures that could not be fetched (connection dropped, server error). They are retried soon.
    pub failed: usize,
    /// Set when today's (the newest) image was downloaded just now: the app then applies it.
    pub apply: Option<String>,
    /// Set when the picture folder cannot be created or written (a missing drive, a read-only
    /// folder, a full disk), so the app can say so instead of blaming the connection.
    pub folder: Option<String>,
}

type Json = serde_json::Value;

fn feed(agent: &ureq::Agent, idx: u32) -> Result<Vec<Json>, String> {
    let url = format!("https://www.bing.com/HPImageArchive.aspx?format=js&idx={idx}&n=8&mkt=en-US");
    let mut resp = agent.get(&url).call().map_err(|e| e.to_string())?;
    let body = resp.body_mut().read_to_string().map_err(|e| e.to_string())?;
    let v: Json = serde_json::from_str(&body).map_err(|e| e.to_string())?;
    Ok(v["images"].as_array().cloned().unwrap_or_default())
}

/// Bing's own date for an image (`startdate` = `yyyymmdd`) as `yyyy-mm-dd`.
fn item_date(item: &Json) -> Option<String> {
    let s = item["startdate"].as_str()?;
    (s.len() == 8 && s.bytes().all(|b| b.is_ascii_digit())).then(|| format!("{}-{}-{}", &s[..4], &s[4..6], &s[6..]))
}

fn head_len(agent: &ureq::Agent, url: &str) -> Option<u64> {
    let resp = agent.head(url).call().ok()?;
    resp.headers().get("content-length")?.to_str().ok()?.parse().ok()
}

/// How far a sync has got, for the progress bar.
#[derive(Clone, Debug, Default)]
pub struct Progress {
    /// Pictures finished so far, out of `total` that were missing from the folder.
    pub done: usize,
    pub total: usize,
    /// Bytes received of the picture being downloaded, and its size when the server says.
    pub received: u64,
    pub length: Option<u64>,
}

impl Progress {
    /// 0.0 to 1.0 across all the pictures, counting the part-downloaded one.
    pub fn fraction(&self) -> f32 {
        if self.total == 0 {
            return 0.0;
        }
        let current = match self.length {
            Some(len) if len > 0 => (self.received as f32 / len as f32).min(1.0),
            _ => 0.0,
        };
        ((self.done as f32 + current) / self.total as f32).clamp(0.0, 1.0)
    }
}

/// Downloads `url` to `target` (through a temp file), calling `on_bytes(received, total)` as data
/// arrives.
fn download(url: &str, target: &Path, on_bytes: &dyn Fn(u64, Option<u64>)) -> Result<(), String> {
    use std::io::{Read, Write};
    let slow: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(180)))
        .build()
        .into();
    // A name unique to this process, so two downloads of the same day can never share a file.
    let tmp = target.with_extension(format!("jpg.{}.part", std::process::id()));
    let result = (|| {
        let mut resp = slow.get(url).call().map_err(|e| e.to_string())?;
        let length: Option<u64> = resp
            .headers()
            .get("content-length")
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.parse().ok());
        let mut file = fs::File::create(&tmp).map_err(|e| e.to_string())?;
        let mut reader = resp.body_mut().as_reader();
        let (mut buf, mut got, mut reported) = (vec![0u8; 64 * 1024], 0u64, 0u64);
        loop {
            let n = reader.read(&mut buf).map_err(|e| e.to_string())?;
            if n == 0 {
                break;
            }
            file.write_all(&buf[..n]).map_err(|e| e.to_string())?;
            got += n as u64;
            if got - reported >= 128 * 1024 {
                reported = got;
                on_bytes(got, length);
            }
        }
        drop(file);
        on_bytes(got, length);
        // A connection that closes early can look like a normal end of the body. Never keep a
        // short or empty picture: it would stay on disk and the day would never be fetched again.
        // (Without a Content-Length, e.g. a chunked reply, there is nothing to compare against.)
        if got == 0 {
            return Err("the download was empty".into());
        }
        if let Some(len) = length
            && got != len
        {
            return Err(format!("the download stopped early ({got} of {len} bytes)"));
        }
        if target.exists() {
            // Someone else produced it while we were downloading; keep theirs.
            return Ok(());
        }
        fs::rename(&tmp, target).map_err(|e| e.to_string())
    })();
    let _ = fs::remove_file(&tmp);
    result
}

/// Keeps the folder in step with Bing, keyed on Bing's own image date (never the title, which
/// differs between markets and updates). Bing's feed reaches back at most 15 days, which is as
/// far as a catch-up can go.
///  * a cheap check first - one small request; if the whole recent feed is already on disk with
///    its details, that is all that happens;
///  * otherwise downloads any day in the window that is missing (catching up after the PC was
///    off) and writes the details file for images that lack one.
/// Images already stored under an older name are recognised by exact UHD byte size.
///
/// `report` is called as the work advances, so the window can show a progress bar.
pub fn sync(report_progress: &dyn Fn(Progress)) -> Result<SyncReport, String> {
    let agent = agent();
    let dir = wall_dir();
    // A fresh install has no picture folder yet.
    if let Err(e) = fs::create_dir_all(&dir) {
        return Ok(SyncReport { folder: Some(format!("cannot create {}: {e}", dir.display())), ..Default::default() });
    }
    clean_stale_parts(&dir);
    let mut items = feed(&agent, 0)?;

    let complete = |items: &[Json]| {
        items.iter().all(|i| {
            item_date(i).is_none_or(|d| {
                dir.join(format!("bing_{d}.jpg")).exists() && dir.join(format!("bing_{d}.json")).exists()
            })
        })
    };
    if complete(&items) {
        return Ok(SyncReport::default());
    }
    // Something needs writing: make sure the folder takes it before fetching anything, so a
    // read-only folder or a full disk is reported as such and no pictures are downloaded in vain.
    if let Err(e) = check_picture_dir(&dir) {
        return Ok(SyncReport { folder: Some(e), ..Default::default() });
    }

    // `idx` is capped at 7 by Bing, so these two calls cover the whole 15-day window.
    for img in feed(&agent, 7)? {
        let base = img["urlbase"].as_str();
        if !items.iter().any(|i| i["urlbase"].as_str() == base) {
            items.push(img);
        }
    }
    let newest = items.first().and_then(item_date);

    // Local images that have no details yet, by file size.
    let mut orphans: HashMap<u64, Vec<PathBuf>> = HashMap::new();
    for e in scan().into_iter().filter(|e| e.meta.is_none()) {
        orphans.entry(e.len).or_default().push(e.path);
    }

    // Pictures that are missing from the folder are what the progress bar counts.
    let total = items
        .iter()
        .filter(|i| item_date(i).is_some_and(|d| !dir.join(format!("bing_{d}.jpg")).exists()))
        .count();
    let mut progress = Progress { total, ..Progress::default() };
    if total > 0 {
        report_progress(progress.clone());
    }

    let mut report = SyncReport::default();
    for item in items {
        let (Some(date), Some(base)) = (item_date(&item), item["urlbase"].as_str()) else { continue };
        let target = dir.join(format!("bing_{date}.jpg"));
        let sidecar = target.with_extension("json");
        let was_missing = !target.exists();

        'item: {
            if !was_missing && sidecar.exists() {
                break 'item; // nothing to do for this day (and no network request needed)
            }

            let json = serde_json::to_string_pretty(&item).map_err(|e| e.to_string())?;
            let uhd = format!("https://www.bing.com{base}_UHD.jpg");
            let len = head_len(&agent, &uhd);

            if !was_missing {
                // We have the image but not its details.
                let size = fs::metadata(&target).ok().map(|m| m.len());
                if len.is_some() && size == len && fs::write(&sidecar, &json).is_ok() {
                    report.sidecars += 1;
                    if let Some(l) = len {
                        orphans.remove(&l);
                    }
                }
                break 'item;
            }
            // Not stored under Bing's date, but maybe under an older, local-date name.
            if let Some(paths) = len.and_then(|l| orphans.remove(&l)) {
                for p in paths {
                    if fs::write(p.with_extension("json"), &json).is_ok() {
                        report.sidecars += 1;
                    }
                }
                break 'item;
            }
            // A missed day: fetch it (4K, then 1080p).
            let fallback = format!("https://www.bing.com{base}_1920x1080.jpg");
            let done = progress.done;
            let on_bytes = |received: u64, length: Option<u64>| {
                report_progress(Progress { done, total, received, length });
            };
            if download(&uhd, &target, &on_bytes).or_else(|_| download(&fallback, &target, &on_bytes)).is_ok() {
                let _ = fs::write(&sidecar, &json);
                report.downloaded += 1;
                if newest.as_deref() == Some(date.as_str()) {
                    report.apply = Some(date);
                }
            } else {
                report.failed += 1;
            }
        }

        if was_missing {
            progress.done += 1;
            report_progress(Progress { done: progress.done, total, received: 0, length: None });
        }
    }
    // A failed download is usually the network, but it can be the folder (gone read-only, disk
    // full, drive unplugged mid-way). One probe write tells them apart.
    if report.failed > 0 {
        report.folder = check_picture_dir(&dir).err();
    }
    Ok(report)
}

/// Returns a downscaled copy of `path`, creating it on first use. The full 4K files are never
/// handed to the GUI, which keeps memory use small. Thumbnails are PNGs with rounded corners
/// baked in (the software renderer ignores rounded corners on images); previews are JPEGs.
pub fn cached(path: &Path, kind: Kind) -> Option<PathBuf> {
    let stem = path.file_stem()?.to_string_lossy().into_owned();
    let (w, h, tag, ext) = match kind {
        // About twice the size they are drawn at, so they stay sharp on high-DPI screens.
        Kind::Thumb => (256, 144, "t2", "png"),
        Kind::Preview => (1600, 900, "p", "jpg"),
    };
    let dir = cache_dir();
    // Keyed on file size as well as name, so a renamed or replaced image never shows a stale copy.
    let len = fs::metadata(path).ok()?.len();
    let out = dir.join(format!("{stem}_{len}_{tag}.{ext}"));
    if out.exists() {
        return Some(out);
    }
    fs::create_dir_all(&dir).ok()?;
    let small = image::open(path).ok()?.thumbnail(w, h);
    // Unique per call, so two jobs for the same picture can never write the same temp file.
    static SEQ: AtomicUsize = AtomicUsize::new(0);
    let tmp = dir.join(format!("{stem}_{len}_{tag}.{}.tmp", SEQ.fetch_add(1, Ordering::Relaxed)));
    match kind {
        Kind::Thumb => {
            let mut rgba = small.to_rgba8();
            round_corners(&mut rgba, 13.0);
            rgba.save_with_format(&tmp, image::ImageFormat::Png).ok()?;
        }
        Kind::Preview => {
            small.to_rgb8().save_with_format(&tmp, image::ImageFormat::Jpeg).ok()?;
        }
    }
    fs::rename(&tmp, &out).ok()?;
    Some(out)
}

/// Decoded thumbnail pixels (width, height, RGBA), ready to hand to the GUI so nothing has to be
/// decoded while the grid scrolls. `None` means the picture itself cannot be read.
pub fn thumb_pixels(path: &Path) -> Option<(u32, u32, Vec<u8>)> {
    if let Some(file) = cached(path, Kind::Thumb) {
        if let Ok(img) = image::open(&file) {
            let img = img.to_rgba8();
            let (w, h) = img.dimensions();
            return Some((w, h, img.into_raw()));
        }
        // A damaged cache file would otherwise be returned forever; drop it so it is rebuilt.
        let _ = fs::remove_file(&file);
    }
    // The cache could not be used (folder missing or read-only, disk full, damaged file): make
    // the thumbnail in memory instead, so a cache problem never looks like a broken picture.
    let mut rgba = image::open(path).ok()?.thumbnail(256, 144).to_rgba8();
    round_corners(&mut rgba, 13.0);
    let (w, h) = rgba.dimensions();
    Some((w, h, rgba.into_raw()))
}

/// Checks that the app can create `dir` and write a file in it, before switching a folder setting
/// there. The probe is removed straight away; its name is one that folder's own clean-up
/// recognises, so a probe that cannot be deleted is tidied up later.
fn check_writable(dir: &Path, probe_name: &str) -> Result<(), String> {
    fs::create_dir_all(dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    let probe = dir.join(probe_name);
    fs::write(&probe, b"probe").map_err(|e| format!("cannot write in {}: {e}", dir.display()))?;
    let _ = fs::remove_file(&probe);
    Ok(())
}

/// Can the cache live in `dir`?
pub fn check_cache_dir(dir: &Path) -> Result<(), String> {
    check_writable(dir, &format!("bing_2000-01-01_0_p.{}.tmp", std::process::id()))
}

/// Can pictures be saved in `dir`?
pub fn check_picture_dir(dir: &Path) -> Result<(), String> {
    check_writable(dir, &format!("bing_2000-01-01.jpg.{}.part", std::process::id()))
}

/// Keeps the cache from growing without bound: previews are about 200 KB each and are only
/// useful for pictures you looked at recently, so all but the 200 newest are removed. Thumbnails
/// are tiny and are left alone. Leftover temp files from a crash are removed too.
pub fn prune_cache() {
    let Ok(rd) = fs::read_dir(cache_dir()) else { return };
    let mut previews = Vec::new();
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        // The cache folder can be one the user chose: never touch a file the app did not make.
        if !is_cache_file(&name) {
            continue;
        }
        let path = e.path();
        let modified = e.metadata().and_then(|m| m.modified()).unwrap_or(std::time::UNIX_EPOCH);
        if name.ends_with(".tmp") {
            // Only leftovers from a crash: a temp file a worker is writing right now is recent.
            let stale = modified.elapsed().is_ok_and(|age| age.as_secs() > 10 * 60);
            if stale {
                let _ = fs::remove_file(path);
            }
        } else if name.ends_with("_p.jpg") {
            previews.push((modified, path));
        }
    }
    previews.sort_by(|a, b| b.0.cmp(&a.0));
    for (_, path) in previews.into_iter().skip(200) {
        let _ = fs::remove_file(path);
    }
}

// ---- Thumbnail job queue --------------------------------------------------------------------
//
// Two worker threads generate thumbnails. Each time one is free it re-reads where the grid is
// looking *right now* and picks the most useful job: the rows on screen first, then the rows
// ahead in the scroll direction, then those behind. Jobs for rows the user has scrolled far
// away from are dropped instead of run. At most two 4K images are decoded at once, which also
// bounds memory.

/// (first visible row << 16) | number of rows on screen.
static VIEW: AtomicUsize = AtomicUsize::new(0);
/// True when the grid is moving towards older pictures (down the list).
static DOWN: AtomicBool = AtomicBool::new(true);

/// What became of a thumbnail request.
#[derive(Debug)]
pub enum ThumbOutcome {
    /// Decoded RGBA pixels: (width, height, pixels).
    Ready(u32, u32, Vec<u8>),
    /// Not attempted: the user scrolled far away, or the list changed. Asking again later is fine.
    Dropped,
    /// The picture could not be read or decoded. Asking again would fail the same way.
    Failed,
}

struct Job {
    path: PathBuf,
    row: usize,
    pinned: bool,
    reply: iced::futures::channel::oneshot::Sender<ThumbOutcome>,
}

static QUEUE: (Mutex<Vec<Job>>, Condvar) = (Mutex::new(Vec::new()), Condvar::new());
static WORKERS: OnceLock<()> = OnceLock::new();

/// Tells the queue which rows are on screen, so it can re-prioritise.
pub fn set_view(first: usize, count: usize, down: bool) {
    VIEW.store((first << 16) | count.min(0xFFFF), Ordering::Relaxed);
    DOWN.store(down, Ordering::Relaxed);
    QUEUE.1.notify_all();
}

/// Cancels everything still waiting (used when the list is replaced and row numbers change).
pub fn clear_queue() {
    let jobs: Vec<Job> = std::mem::take(&mut *QUEUE.0.lock().unwrap_or_else(|e| e.into_inner()));
    for job in jobs {
        let _ = job.reply.send(ThumbOutcome::Dropped);
    }
}

/// Lower is more urgent; `None` means the user has scrolled too far away to bother.
fn score(row: usize, pinned: bool) -> Option<i64> {
    if pinned {
        return Some(-1);
    }
    let v = VIEW.load(Ordering::Relaxed);
    let (first, count) = ((v >> 16) as i64, (v & 0xFFFF) as i64);
    let row = row as i64;
    let distance = if row < first {
        first - row
    } else if row >= first + count {
        row - (first + count) + 1
    } else {
        0
    };
    if distance > 6 {
        return None;
    }
    let ahead = if DOWN.load(Ordering::Relaxed) { row >= first + count } else { row < first };
    Some(distance * 2 - i64::from(ahead))
}

fn worker() {
    loop {
        let job = {
            let mut queue = QUEUE.0.lock().unwrap_or_else(|e| e.into_inner());
            loop {
                let mut i = 0;
                while i < queue.len() {
                    if score(queue[i].row, queue[i].pinned).is_none() {
                        let stale = queue.swap_remove(i);
                        let _ = stale.reply.send(ThumbOutcome::Dropped);
                    } else {
                        i += 1;
                    }
                }
                let best = queue
                    .iter()
                    .enumerate()
                    .filter_map(|(i, j)| score(j.row, j.pinned).map(|s| (s, j.row, i)))
                    .min();
                match best {
                    Some((_, _, i)) => break queue.swap_remove(i),
                    None => queue = QUEUE.1.wait(queue).unwrap_or_else(|e| e.into_inner()),
                }
            }
        };
        let outcome = match thumb_pixels(&job.path) {
            Some((w, h, px)) => ThumbOutcome::Ready(w, h, px),
            None => ThumbOutcome::Failed,
        };
        let _ = job.reply.send(outcome);
    }
}

/// Queues a thumbnail for the picture shown at `row` of the grid. Resolves to its decoded pixels,
/// to `Dropped` if the job was not run (scrolled away, list changed), or to `Failed` if the
/// picture could not be read.
pub fn request_thumb(path: PathBuf, row: usize, pinned: bool) -> impl std::future::Future<Output = ThumbOutcome> {
    WORKERS.get_or_init(|| {
        for _ in 0..2 {
            std::thread::spawn(worker);
        }
    });
    let (reply, rx) = iced::futures::channel::oneshot::channel();
    QUEUE.0.lock().unwrap_or_else(|e| e.into_inner()).push(Job { path, row, pinned, reply });
    QUEUE.1.notify_one();
    async move { rx.await.unwrap_or(ThumbOutcome::Dropped) }
}

/// Makes the four corners transparent with an anti-aliased circular edge of the given radius.
fn round_corners(img: &mut image::RgbaImage, radius: f32) {
    let (w, h) = img.dimensions();
    let r = radius.min(w as f32 / 2.0).min(h as f32 / 2.0);
    let n = r.ceil() as u32;
    for dy in 0..n {
        for dx in 0..n {
            // Distance of the pixel centre from the corner arc's centre.
            let (px, py) = (dx as f32 + 0.5, dy as f32 + 0.5);
            let dist = ((r - px).powi(2) + (r - py).powi(2)).sqrt();
            let alpha = (r - dist + 0.5).clamp(0.0, 1.0);
            if alpha >= 1.0 {
                continue;
            }
            for (x, y) in [(dx, dy), (w - 1 - dx, dy), (dx, h - 1 - dy), (w - 1 - dx, h - 1 - dy)] {
                let p = img.get_pixel_mut(x, y);
                p.0[3] = (p.0[3] as f32 * alpha) as u8;
            }
        }
    }
}

pub const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];

/// `2026-12-02` -> `2 Dec 2026` (or `2 Dec` when `year` is false).
pub fn pretty_date(d: &str, year: bool) -> String {
    let mut it = d.split('-');
    let (Some(y), Some(m), Some(day)) = (it.next(), it.next(), it.next()) else {
        return d.to_string();
    };
    let month = m.parse::<usize>().ok().and_then(|m| MONTHS.get(m.wrapping_sub(1))).copied().unwrap_or("?");
    let day = day.trim_start_matches('0');
    if year { format!("{day} {month} {y}") } else { format!("{day} {month}") }
}

// ---- Folders --------------------------------------------------------------------------------

/// `%LOCALAPPDATA%\bing-wall`: settings, and the cache unless another folder was chosen.
fn app_data_dir() -> PathBuf {
    std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
        .join("bing-wall")
}

/// Where pictures go when no folder has been chosen: `wallpapers` inside your Pictures folder
/// (following OneDrive or other redirection). Existing installs that already have pictures in
/// `%USERPROFILE%\Pictures\wallpapers` keep using it.
pub fn default_wall_dir() -> PathBuf {
    let home = std::env::var_os("USERPROFILE").map(PathBuf::from).unwrap_or_default();
    let legacy = home.join("Pictures").join("wallpapers");
    if legacy.is_dir() {
        return legacy;
    }
    crate::sys::pictures_folder().unwrap_or_else(|| home.join("Pictures")).join("wallpapers")
}

/// The picture folder: the one chosen in Settings, or the default.
pub fn wall_dir() -> PathBuf {
    setting_str("pictures_dir").map(PathBuf::from).unwrap_or_else(default_wall_dir)
}

pub fn set_wall_dir(dir: &Path) {
    set_setting_str("pictures_dir", Some(&dir.to_string_lossy()));
}

pub fn default_cache_dir() -> PathBuf {
    app_data_dir().join("cache")
}

/// The thumbnail and preview cache: the folder chosen in Settings, or the default.
pub fn cache_dir() -> PathBuf {
    setting_str("cache_dir").map(PathBuf::from).unwrap_or_else(default_cache_dir)
}

pub fn set_cache_dir(dir: &Path) {
    set_setting_str("cache_dir", Some(&dir.to_string_lossy()));
}

/// True for `YYYY-MM-DD`.
fn is_date(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 10 && b.iter().enumerate().all(|(i, c)| if i == 4 || i == 7 { *c == b'-' } else { c.is_ascii_digit() })
}

/// True only for a file this app put in the cache. The name must be exactly
/// `bing_<YYYY-MM-DD>_<size>_<tag>.<ext>` with tag/ext `t2.png` or `p.jpg` (or the older `t.png`
/// and `t.jpg`), or the temp form `bing_<YYYY-MM-DD>_<size>_<tag>.<n>.tmp` used while one is
/// being written. Clearing and trimming the cache only ever delete these, so a cache folder that
/// also holds the user's own files is safe.
fn is_cache_file(name: &str) -> bool {
    let Some(rest) = name.strip_prefix("bing_") else { return false };
    let (Some(date), Some(rest)) = (rest.get(..10), rest.get(10..)) else { return false };
    let Some(rest) = rest.strip_prefix('_') else { return false };
    if !is_date(date) {
        return false;
    }
    // The first versions of the app left the size out of the name.
    if matches!(rest, "t.jpg" | "p.jpg" | "t.png") {
        return true;
    }
    let Some((size, tail)) = rest.split_once('_') else { return false };
    if size.is_empty() || !size.bytes().all(|b| b.is_ascii_digit()) {
        return false;
    }
    if matches!(tail, "t2.png" | "p.jpg" | "t.png" | "t.jpg") {
        return true;
    }
    // Temp file while writing: <tag>.<sequence>.tmp
    let Some(core) = tail.strip_suffix(".tmp") else { return false };
    let Some((tag, seq)) = core.split_once('.') else { return false };
    matches!(tag, "t2" | "p") && !seq.is_empty() && seq.bytes().all(|b| b.is_ascii_digit())
}

fn cache_files(dir: &Path) -> Vec<(PathBuf, u64)> {
    let Ok(rd) = fs::read_dir(dir) else { return Vec::new() };
    rd.flatten()
        .filter(|e| is_cache_file(&e.file_name().to_string_lossy()))
        .map(|e| (e.path(), e.metadata().map(|m| m.len()).unwrap_or(0)))
        .collect()
}

/// Bytes used by the app's files in a cache folder.
pub fn cache_size(dir: &Path) -> u64 {
    cache_files(dir).iter().map(|(_, n)| n).sum()
}

/// Deletes the app's files from a cache folder; returns the bytes freed.
pub fn clear_cache(dir: &Path) -> u64 {
    cache_files(dir).into_iter().filter(|(p, _)| fs::remove_file(p).is_ok()).map(|(_, n)| n).sum()
}

/// True for a picture this app saves (`bing_YYYY-MM-DD.jpg`) or its details file.
fn is_picture_file(name: &str) -> bool {
    let Some(rest) = name.strip_prefix("bing_") else { return false };
    let Some(date) = rest.strip_suffix(".jpg").or_else(|| rest.strip_suffix(".json")) else { return false };
    is_date(date)
}

#[derive(Clone, Debug, Default)]
pub struct MoveReport {
    pub moved: usize,
    /// Already present in the new folder, so left where they were.
    pub skipped: usize,
    /// Copied to the new folder, but the original could not be deleted (another program had it
    /// open). Both copies exist.
    pub copied: usize,
    /// Could not be copied; the picture and its details file are still in the old folder.
    pub failed: usize,
    /// Pictures that reached the new folder but whose details file could not follow them.
    pub details_left: usize,
}

enum FileMove {
    Moved,
    /// The copy is in place but the original could not be deleted.
    Copied,
    Failed,
}

/// Moves one file to `dest` (which must not exist). Within one drive this is a rename. Across
/// drives the file is copied to `<name>.part` next to `dest`, renamed into place once complete,
/// and only then is the original deleted, so a half-written copy never sits under the real name.
fn move_file(src: &Path, dest: &Path) -> FileMove {
    if fs::rename(src, dest).is_ok() {
        return FileMove::Moved;
    }
    let name = dest.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let part = dest.with_file_name(format!("{name}.part"));
    if fs::copy(src, &part).is_err() || fs::rename(&part, dest).is_err() {
        let _ = fs::remove_file(&part);
        return FileMove::Failed;
    }
    if fs::remove_file(src).is_ok() { FileMove::Moved } else { FileMove::Copied }
}

/// True for a temp file the app writes into the picture folder: `bing_<date>.jpg.part` and
/// `bing_<date>.json.part` while moving, `bing_<date>.jpg.<pid>.part` while downloading.
fn is_part_file(name: &str) -> bool {
    let Some(core) = name.strip_suffix(".part") else { return false };
    let core = match core.rsplit_once('.') {
        Some((head, pid)) if head.ends_with(".jpg") && !pid.is_empty() && pid.bytes().all(|b| b.is_ascii_digit()) => head,
        _ => core,
    };
    is_picture_file(core)
}

/// Deletes the app's own temp files that a crash or a forced exit left in a picture folder.
/// Only files older than 10 minutes are touched, so a copy or download in progress is safe.
pub fn clean_stale_parts(dir: &Path) {
    let Ok(rd) = fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        if !is_part_file(&e.file_name().to_string_lossy()) {
            continue;
        }
        let old = e
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.elapsed().ok())
            .is_some_and(|age| age.as_secs() > 10 * 60);
        if old {
            let _ = fs::remove_file(e.path());
        }
    }
}

/// Moves the pictures and their details files from `from` to `to`, calling `progress(done,
/// total)` as it goes. A file that already exists in `to` is never overwritten. A picture's
/// details file follows it only once the picture is in the new folder, so the two never get
/// separated. Errors only for problems with the folders themselves; per-picture problems are
/// counted in the report.
pub fn move_pictures(from: &Path, to: &Path, progress: &dyn Fn(usize, usize)) -> Result<MoveReport, String> {
    fs::create_dir_all(to).map_err(|e| format!("cannot create {}: {e}", to.display()))?;
    clean_stale_parts(to);
    let pictures: Vec<PathBuf> = fs::read_dir(from)
        .map_err(|e| format!("cannot read {}: {e}", from.display()))?
        .flatten()
        .filter(|e| {
            let n = e.file_name().to_string_lossy().into_owned();
            n.ends_with(".jpg") && is_picture_file(&n)
        })
        .map(|e| e.path())
        .collect();
    let total = pictures.len();
    let mut report = MoveReport::default();
    for (i, jpg) in pictures.iter().enumerate() {
        let Some(name) = jpg.file_name() else { continue };
        let dest = to.join(name);
        let in_new_folder = if dest.exists() {
            report.skipped += 1;
            true
        } else {
            match move_file(jpg, &dest) {
                FileMove::Moved => {
                    report.moved += 1;
                    true
                }
                FileMove::Copied => {
                    report.copied += 1;
                    true
                }
                FileMove::Failed => {
                    report.failed += 1;
                    false
                }
            }
        };
        // The details file goes wherever its picture is.
        let (json, json_dest) = (jpg.with_extension("json"), dest.with_extension("json"));
        if in_new_folder && json.exists() && !json_dest.exists() {
            let follows = match move_file(&json, &json_dest) {
                FileMove::Moved | FileMove::Copied => true,
                // Last resort: a plain copy, leaving the original where it is.
                FileMove::Failed => fs::copy(&json, &json_dest).is_ok(),
            };
            if !follows {
                report.details_left += 1;
            }
        }
        if (i + 1) % 8 == 0 || i + 1 == total {
            progress(i + 1, total);
        }
    }
    Ok(report)
}

/// Number of pictures (`bing_YYYY-MM-DD.jpg`) in a folder.
pub fn count_pictures(dir: &Path) -> usize {
    fs::read_dir(dir)
        .map(|rd| {
            rd.flatten()
                .filter(|e| {
                    let n = e.file_name().to_string_lossy().into_owned();
                    n.ends_with(".jpg") && is_picture_file(&n)
                })
                .count()
        })
        .unwrap_or(0)
}

// ---- Settings ---------------------------------------------------------------------------------

fn settings_path() -> PathBuf {
    app_data_dir().join("settings.txt")
}

/// One lock for every read and write of `settings.txt`. Settings are written from the UI thread
/// but read from background work too (the picture and cache folders), and a change is a
/// read-modify-write of the whole file: without the lock two changes could drop each other's key.
static SETTINGS_LOCK: Mutex<()> = Mutex::new(());

fn settings_lock() -> std::sync::MutexGuard<'static, ()> {
    SETTINGS_LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

/// Reads a text setting from `settings.txt` (lines of `key=value`).
pub fn setting_str(key: &str) -> Option<String> {
    let _guard = settings_lock();
    let text = fs::read_to_string(settings_path()).ok()?;
    text.lines()
        .filter_map(|l| l.split_once('='))
        .find(|(k, _)| k.trim() == key)
        .map(|(_, v)| v.trim().to_string())
        .filter(|v| !v.is_empty())
}

/// Stores (or with `None`, removes) a text setting, keeping the other lines as they are.
pub fn set_setting_str(key: &str, value: Option<&str>) {
    let _guard = settings_lock();
    let path = settings_path();
    let mut lines: Vec<String> = fs::read_to_string(&path)
        .unwrap_or_default()
        .lines()
        .filter(|l| l.split_once('=').is_none_or(|(k, _)| k.trim() != key))
        .map(str::to_string)
        .collect();
    if let Some(v) = value {
        lines.push(format!("{key}={v}"));
    }
    let text = lines.join("\n") + "\n";
    let _ = write_atomic(&path, &text);
}

fn temp_sibling(path: &Path, suffix: &str) -> PathBuf {
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    path.with_file_name(format!("{name}.{}.{suffix}", std::process::id()))
}

fn rename_retry(from: &Path, to: &Path) -> std::io::Result<()> {
    let mut last = None;
    for i in 0..5 {
        if i > 0 {
            std::thread::sleep(Duration::from_millis(50));
        }
        match fs::rename(from, to) {
            Ok(()) => return Ok(()),
            Err(e) => last = Some(e),
        }
    }
    Err(last.unwrap_or_else(|| std::io::Error::other("rename failed")))
}

// Write a temp file, flush it to disk, then rename it over the old one. A crash or power cut
// leaves either the old file or the new one, never a half-written one (which would silently
// reset the picture folder and every other setting to the defaults).
fn write_atomic(path: &Path, text: &str) -> std::io::Result<()> {
    use std::io::Write;
    if let Some(dir) = path.parent() {
        let _ = fs::create_dir_all(dir);
    }
    let tmp = temp_sibling(path, "tmp");
    let written = (|| {
        let mut f = fs::File::create(&tmp)?;
        f.write_all(text.as_bytes())?;
        f.sync_all()
    })();
    if written.is_ok() && rename_retry(&tmp, path).is_ok() {
        return Ok(());
    }
    // The file is held open elsewhere (an editor, a scanner): better a plain write than a lost
    // setting.
    let _ = fs::remove_file(&tmp);
    fs::write(path, text)
}

// ---- Favourites -------------------------------------------------------------------------------

fn favourites_path() -> PathBuf {
    app_data_dir().join("favourites.txt")
}

static FAVOURITES_LOCK: Mutex<()> = Mutex::new(());

fn favourites_lock() -> std::sync::MutexGuard<'static, ()> {
    FAVOURITES_LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

/// Loads persisted favourite picture dates (`YYYY-MM-DD`) from `%LOCALAPPDATA%\bing-wall\favourites.txt`.
pub fn load_favourites() -> std::collections::HashSet<String> {
    let _guard = favourites_lock();
    let Ok(text) = fs::read_to_string(favourites_path()) else {
        return std::collections::HashSet::new();
    };
    text.lines()
        .map(str::trim)
        .filter(|s| is_date(s))
        .map(str::to_string)
        .collect()
}

/// Persists favourite picture dates (`YYYY-MM-DD`) atomically to `%LOCALAPPDATA%\bing-wall\favourites.txt`.
pub fn save_favourites(favs: &std::collections::HashSet<String>) -> Result<(), String> {
    let _guard = favourites_lock();
    let mut dates: Vec<&str> = favs.iter().map(String::as_str).filter(|s| is_date(s)).collect();
    dates.sort_unstable();
    let text = if dates.is_empty() { String::new() } else { dates.join("\n") + "\n" };
    write_atomic(&favourites_path(), &text).map_err(|e| e.to_string())
}

#[derive(Clone, Debug)]
pub struct ExportReport {
    pub exported: usize,
    pub missing: usize,
    pub dest: PathBuf,
}

/// Writes `files` into a ZIP archive at `dest` (Stored compression) via a temp file and rename.
pub fn export_favourites_zip(files: &[PathBuf], dest: &Path) -> Result<ExportReport, String> {
    if files.is_empty() {
        return Err("No favourite pictures to export.".into());
    }
    if let Some(parent) = dest.parent().filter(|p| !p.as_os_str().is_empty()) {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let tmp = temp_sibling(dest, "part");

    let res = (|| -> Result<(usize, usize), String> {
        let f = fs::File::create(&tmp).map_err(|e| e.to_string())?;
        let mut zw = zip::ZipWriter::new(std::io::BufWriter::new(f));
        let opts = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
        let mut seen = std::collections::HashSet::new();
        let (mut exported, mut missing) = (0usize, 0usize);

        for src in files {
            let Some(name) = src.file_name().and_then(|n| n.to_str()).map(str::to_string) else {
                continue;
            };
            if !seen.insert(name.clone()) {
                continue;
            }
            let mut input = match fs::File::open(src) {
                Ok(f) => f,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    missing += 1;
                    continue;
                }
                Err(e) => return Err(format!("{name}: {e}")),
            };
            zw.start_file(&name, opts).map_err(|e| e.to_string())?;
            std::io::copy(&mut input, &mut zw).map_err(|e| format!("{name}: {e}"))?;
            exported += 1;
        }
        if exported == 0 {
            drop(zw);
            return Err("None of the favourite picture files were found on disk.".into());
        }
        let buf = zw.finish().map_err(|e| e.to_string())?;
        let file = buf.into_inner().map_err(|e| e.into_error().to_string())?;
        file.sync_all().map_err(|e| e.to_string())?;
        Ok((exported, missing))
    })();

    match res {
        Ok((exported, missing)) => {
            if let Err(e) = rename_retry(&tmp, dest) {
                let _ = fs::remove_file(&tmp);
                return Err(e.to_string());
            }
            Ok(ExportReport { exported, missing, dest: dest.to_path_buf() })
        }
        Err(e) => {
            let _ = fs::remove_file(&tmp);
            Err(e)
        }
    }
}

/// Reads a yes/no setting (`key=1` or `key=0`).
pub fn setting(key: &str, default: bool) -> bool {
    setting_str(key).map_or(default, |v| v == "1")
}

pub fn set_setting(key: &str, on: bool) {
    set_setting_str(key, Some(if on { "1" } else { "0" }));
}

/// Whether the GPU renderer was chosen (default: no, to keep memory use low).
pub fn load_gpu() -> bool {
    setting("gpu", false)
}

pub fn save_gpu(on: bool) {
    set_setting("gpu", on);
}

impl Entry {
    /// Identity of the picture, stable across list reloads (unlike its position in the list).
    pub fn key(&self) -> String {
        format!("{}_{}", self.date, self.len)
    }
}
