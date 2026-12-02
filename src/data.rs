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

pub fn wall_dir() -> PathBuf {
    // Developer override, handy for testing against a large synthetic library.
    if let Some(dir) = std::env::var_os("BING_WALL_DIR") {
        return PathBuf::from(dir);
    }
    let home = std::env::var_os("USERPROFILE").map(PathBuf::from).unwrap_or_default();
    home.join("Pictures").join("wallpapers")
}

fn cache_dir() -> PathBuf {
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    base.join("bing-wall").join("cache")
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
            let b = date.as_bytes();
            let shaped = b.len() == 10 && b.iter().enumerate().all(|(i, c)| if i == 4 || i == 7 { *c == b'-' } else { c.is_ascii_digit() });
            if !shaped {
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
    let test_folder = std::env::var_os("BING_WALL_DIR").is_some();
    let agent = agent();
    let dir = wall_dir();
    // A fresh install has no picture folder yet.
    fs::create_dir_all(&dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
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
    if test_folder {
        report.apply = None; // a test folder must never change the real wallpaper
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
/// decoded while the grid scrolls.
pub fn thumb_pixels(path: &Path) -> Option<(u32, u32, Vec<u8>)> {
    let file = cached(path, Kind::Thumb)?;
    let Some(img) = image::open(&file).ok() else {
        // A damaged cache file would otherwise be returned forever; drop it so it is rebuilt.
        let _ = fs::remove_file(&file);
        return None;
    };
    let img = img.to_rgba8();
    let (w, h) = img.dimensions();
    Some((w, h, img.into_raw()))
}

/// Keeps the cache from growing without bound: previews are about 200 KB each and are only
/// useful for pictures you looked at recently, so all but the 200 newest are removed. Thumbnails
/// are tiny and are left alone. Leftover temp files from a crash are removed too.
pub fn prune_cache() {
    let Ok(rd) = fs::read_dir(cache_dir()) else { return };
    let mut previews = Vec::new();
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        let path = e.path();
        if name.ends_with(".tmp") {
            let _ = fs::remove_file(path);
        } else if name.ends_with("_p.jpg") {
            let modified = e.metadata().and_then(|m| m.modified()).unwrap_or(std::time::UNIX_EPOCH);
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

type Pixels = Option<(u32, u32, Vec<u8>)>;

struct Job {
    path: PathBuf,
    row: usize,
    pinned: bool,
    reply: iced::futures::channel::oneshot::Sender<Pixels>,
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
        let _ = job.reply.send(None);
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
                        let _ = stale.reply.send(None);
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
        let _ = job.reply.send(thumb_pixels(&job.path));
    }
}

/// Queues a thumbnail for the picture shown at `row` of the grid; resolves to its decoded RGBA
/// pixels, or `None` if it was dropped because the user scrolled away (or could not be read).
pub fn request_thumb(path: PathBuf, row: usize, pinned: bool) -> impl std::future::Future<Output = Pixels> {
    WORKERS.get_or_init(|| {
        for _ in 0..2 {
            std::thread::spawn(worker);
        }
    });
    let (reply, rx) = iced::futures::channel::oneshot::channel();
    QUEUE.0.lock().unwrap_or_else(|e| e.into_inner()).push(Job { path, row, pinned, reply });
    QUEUE.1.notify_one();
    async move { rx.await.ok().flatten() }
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

fn settings_path() -> PathBuf {
    cache_dir().parent().map(|p| p.join("settings.txt")).unwrap_or_else(|| PathBuf::from("settings.txt"))
}

/// Whether the GPU renderer was chosen (default: no, to keep memory use low).
pub fn load_gpu() -> bool {
    fs::read_to_string(settings_path()).map(|s| s.lines().any(|l| l.trim() == "gpu=1")).unwrap_or(false)
}

pub fn save_gpu(on: bool) {
    let path = settings_path();
    if let Some(dir) = path.parent() {
        let _ = fs::create_dir_all(dir);
    }
    let _ = fs::write(path, if on { "gpu=1\n" } else { "gpu=0\n" });
}

impl Entry {
    /// Identity of the picture, stable across list reloads (unlike its position in the list).
    pub fn key(&self) -> String {
        format!("{}_{}", self.date, self.len)
    }
}

#[cfg(test)]
mod bench {
    use super::*;
    use std::time::Instant;

    /// `cargo test --release bench_cold_thumbs -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn bench_cold_thumbs() {
        let src: Vec<PathBuf> = scan().into_iter().take(12).map(|e| e.path).collect();
        let dir = std::env::temp_dir().join("bw_bench");
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let mut files = Vec::new();
        for (i, s) in src.iter().enumerate() {
            let f = dir.join(format!("bing_2009-01-{:02}.jpg", i + 1));
            fs::hard_link(s, &f).unwrap();
            files.push(f);
        }
        let mut t_thumb = Vec::new();
        for f in &files {
            let t = Instant::now();
            thumb_pixels(f).unwrap();
            t_thumb.push(t.elapsed().as_millis());
        }
        let t = Instant::now();
        for f in &files {
            thumb_pixels(f).unwrap();
        }
        let warm = t.elapsed().as_millis() as f64 / files.len() as f64;
        let t = Instant::now();
        let p = cached(&files[0], Kind::Preview).unwrap();
        let prev = t.elapsed().as_millis();
        println!("cold thumbnail ms per image: {t_thumb:?}");
        println!("avg cold = {:.0} ms, warm (cached PNG -> pixels) = {warm:.1} ms, cold preview = {prev} ms", t_thumb.iter().sum::<u128>() as f64 / t_thumb.len() as f64);
        let _ = fs::remove_dir_all(&dir);
        let _ = p;
    }
}
