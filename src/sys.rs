//! Windows glue: set wallpaper, single-instance guard, generated app icon.

use std::{os::windows::ffi::OsStrExt, path::{Path, PathBuf}, process::Command};
use windows_sys::Win32::{
    Foundation::{CloseHandle, ERROR_ALREADY_EXISTS, ERROR_FILE_NOT_FOUND, GetLastError, WAIT_OBJECT_0},
    System::{
        Registry::{HKEY_CURRENT_USER, REG_SZ, RRF_RT_REG_SZ, RegDeleteKeyValueW, RegGetValueW, RegSetKeyValueW},
        Threading::{
            CreateEventW, CreateMutexW, EVENT_MODIFY_STATE, INFINITE, OpenEventW, SetEvent, WaitForSingleObject,
        },
    },
    UI::WindowsAndMessaging::{SPI_SETDESKWALLPAPER, SPIF_SENDCHANGE, SPIF_UPDATEINIFILE, SystemParametersInfoW},
};

const DESKTOP_KEY: &str = r"Control Panel\Desktop";

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

fn reg_set(name: &str, value: &str) {
    let (key, name, value) = (wide(DESKTOP_KEY), wide(name), wide(value));
    unsafe {
        RegSetKeyValueW(
            HKEY_CURRENT_USER,
            key.as_ptr(),
            name.as_ptr(),
            REG_SZ,
            value.as_ptr().cast(),
            (value.len() * 2) as u32,
        );
    }
}

/// Applies `path` as the desktop background using the "Fill" style.
pub fn set_wallpaper(path: &Path) -> Result<(), String> {
    reg_set("WallpaperStyle", "10");
    reg_set("TileWallpaper", "0");
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    let ok = unsafe {
        SystemParametersInfoW(
            SPI_SETDESKWALLPAPER,
            0,
            wide.as_ptr() as *mut _,
            SPIF_UPDATEINIFILE | SPIF_SENDCHANGE,
        )
    };
    if ok != 0 { Ok(()) } else { Err("Windows rejected the wallpaper change".into()) }
}

/// Asks Windows to page out this process' idle memory (used while parked in the tray).
pub fn trim_memory() {
    unsafe {
        windows_sys::Win32::System::ProcessStatus::K32EmptyWorkingSet(
            windows_sys::Win32::System::Threading::GetCurrentProcess(),
        );
    }
}

/// True when another copy of the app already owns the tray icon.
pub fn already_running() -> bool {
    let name: Vec<u16> = "Local\\BingWallGuiSingleInstance".encode_utf16().chain(Some(0)).collect();
    unsafe {
        let handle = CreateMutexW(std::ptr::null(), 0, name.as_ptr());
        if handle.is_null() {
            return false;
        }
        // Keep our handle only when we are the first copy; otherwise release it so the name
        // can be reclaimed once the other copy quits.
        if GetLastError() == ERROR_ALREADY_EXISTS {
            CloseHandle(handle);
            true
        } else {
            false
        }
    }
}

/// A small procedurally drawn icon (sun over two mountains on a rounded blue tile).
pub fn icon_rgba(n: u32) -> Vec<u8> {
    let mut px = vec![0u8; (n * n * 4) as usize];
    let nf = n as f32;
    for y in 0..n {
        for x in 0..n {
            let (fx, fy) = ((x as f32 + 0.5) / nf, (y as f32 + 0.5) / nf);

            // Rounded-square mask (signed distance, anti-aliased).
            let r = 0.22;
            let (qx, qy) = ((fx - 0.5).abs() - (0.5 - r), (fy - 0.5).abs() - (0.5 - r));
            let d = (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt() + qx.max(qy).min(0.0) - r;
            let alpha = (0.5 - d * nf).clamp(0.0, 1.0);
            if alpha <= 0.0 {
                continue;
            }

            // Sky gradient.
            let t = fy;
            let mut c = [0.16 + 0.10 * t, 0.40 + 0.12 * t, 0.78 - 0.10 * t];

            // Sun.
            let (sx, sy) = (fx - 0.70, fy - 0.30);
            if (sx * sx + sy * sy).sqrt() < 0.11 {
                c = [1.0, 0.82, 0.30];
            }
            // Far ridge, then near peak.
            if fy >= 0.55 + (fx - 0.72).abs() {
                c = [0.72, 0.84, 0.97];
            }
            if fy >= 0.38 + (fx - 0.36).abs() * 1.05 {
                c = [0.98, 0.99, 1.0];
            }

            let i = ((y * n + x) * 4) as usize;
            px[i] = (c[0] * 255.0) as u8;
            px[i + 1] = (c[1] * 255.0) as u8;
            px[i + 2] = (c[2] * 255.0) as u8;
            px[i + 3] = (alpha * 255.0) as u8;
        }
    }
    px
}

/// Procedurally drawn heart icon (`n x n` RGBA) with no heavy background disc — just a crisp
/// heart (`filled = true` coral-red, `filled = false` white outline) and a soft 1–2 px edge
/// shadow for legibility over bright wallpapers.
pub fn heart_rgba(n: u32, filled: bool) -> Vec<u8> {
    let mut px = vec![0u8; (n * n * 4) as usize];
    let nf = n as f32;
    let scale = 1.55_f32;
    let stroke_half = (nf * 0.048).max(1.3);
    let shadow_w = (nf * 0.075).max(2.0);
    let shadow_rgb = [0.04_f32, 0.05, 0.07];
    let heart_rgb = if filled { [0.957_f32, 0.247, 0.369] } else { [0.98_f32, 0.98, 0.99] };

    for y in 0..n {
        for x in 0..n {
            let (fx, fy) = ((x as f32 + 0.5) / nf, (y as f32 + 0.5) / nf);

            // Exact 2D heart SDF (origin at bottom tip, +y up).
            let hx = ((fx - 0.5) * scale).abs();
            let hy = (0.5 - fy) * scale + 0.53;
            let d = if hx + hy > 1.0 {
                (hx - 0.25).hypot(hy - 0.75) - std::f32::consts::SQRT_2 * 0.25
            } else {
                let d1 = hx * hx + (hy - 1.0) * (hy - 1.0);
                let m = 0.5 * (hx + hy).max(0.0);
                let d2 = (hx - m) * (hx - m) + (hy - m) * (hy - m);
                d1.min(d2).sqrt() * if hx < hy { -1.0 } else { 1.0 }
            };
            let d_px = d * (nf / scale);
            let (heart_alpha, edge_dist) = if filled {
                ((0.5 - d_px).clamp(0.0, 1.0), d_px.max(0.0))
            } else {
                ((0.5 + stroke_half - d_px.abs()).clamp(0.0, 1.0), (d_px.abs() - stroke_half).max(0.0))
            };
            let shadow_alpha = (1.0 - (edge_dist / shadow_w)).clamp(0.0, 1.0).powi(2) * 0.36;

            let out_a = heart_alpha + shadow_alpha * (1.0 - heart_alpha);
            if out_a <= 0.0 {
                continue;
            }
            let inv = 1.0 / out_a;
            let i = ((y * n + x) * 4) as usize;
            for c in 0..3 {
                let v = (heart_rgb[c] * heart_alpha + shadow_rgb[c] * shadow_alpha * (1.0 - heart_alpha)) * inv;
                px[i + c] = (v.clamp(0.0, 1.0) * 255.0).round() as u8;
            }
            px[i + 3] = (out_a.clamp(0.0, 1.0) * 255.0).round() as u8;
        }
    }
    px
}

/// The wallpaper path Windows has on record (HKCU\Control Panel\Desktop\WallPaper), read
/// in-process instead of spawning `reg.exe`.
pub fn current_wallpaper() -> Option<PathBuf> {
    let (key, name) = (wide(DESKTOP_KEY), wide("WallPaper"));
    let mut buf = vec![0u16; 1024];
    let mut size = (buf.len() * 2) as u32;
    let rc = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            key.as_ptr(),
            name.as_ptr(),
            RRF_RT_REG_SZ,
            std::ptr::null_mut(),
            buf.as_mut_ptr().cast(),
            &mut size,
        )
    };
    if rc != 0 {
        return None;
    }
    let chars = (size as usize / 2).saturating_sub(1).min(buf.len());
    let s = String::from_utf16_lossy(&buf[..chars]);
    (!s.is_empty()).then(|| PathBuf::from(s))
}

/// Starts a fresh copy of this program that waits for this one to exit. Returns whether the new
/// copy was actually started.
pub fn restart_self() -> bool {
    std::env::current_exe()
        .ok()
        .and_then(|exe| Command::new(exe).arg("--restarted").spawn().ok())
        .is_some()
}

/// Like [`already_running`], but waits up to 30 seconds for the previous copy to quit (used when
/// we were started by a restart). A copy that is closing normally takes well under a second, but
/// a busy or slow PC can hold it up, and giving up too early would leave no copy running at all.
pub fn already_running_after_wait(wait: bool) -> bool {
    let tries = if wait { 300 } else { 1 };
    for i in 0..tries {
        if !already_running() {
            return false;
        }
        if i + 1 < tries {
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
    }
    true
}

// ---- Second launch -> show the running copy ------------------------------------------------------

const SHOW_EVENT: &str = "Local\\BingWallGuiShow";
static SHOW_HANDLE: std::sync::OnceLock<usize> = std::sync::OnceLock::new();

/// Creates the event a second launch uses to ask this copy to show its window.
pub fn create_show_event() {
    SHOW_HANDLE.get_or_init(|| {
        let name = wide(SHOW_EVENT);
        // Auto-reset, initially unsignalled.
        unsafe { CreateEventW(std::ptr::null(), 0, 0, name.as_ptr()) as usize }
    });
}

/// Blocks until another launch asks us to show the window. Returns false if there is no event.
pub fn wait_for_show_request() -> bool {
    let Some(&handle) = SHOW_HANDLE.get() else { return false };
    if handle == 0 {
        return false;
    }
    unsafe { WaitForSingleObject(handle as *mut _, INFINITE) == WAIT_OBJECT_0 }
}

/// Called by a second launch: tells the running copy to show its window.
pub fn ask_running_copy_to_show() {
    let name = wide(SHOW_EVENT);
    unsafe {
        let handle = OpenEventW(EVENT_MODIFY_STATE, 0, name.as_ptr());
        if !handle.is_null() {
            SetEvent(handle);
            CloseHandle(handle);
        }
    }
}

// ---- "Start with Windows" ------------------------------------------------------------------------

const RUN_KEY: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";
const RUN_VALUE: &str = "BingWallpapers";

/// True when the startup entry exists (whatever program it points at).
pub fn autostart_enabled() -> bool {
    let (key, name) = (wide(RUN_KEY), wide(RUN_VALUE));
    let mut size = 0u32;
    let rc = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            key.as_ptr(),
            name.as_ptr(),
            RRF_RT_REG_SZ,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            &mut size,
        )
    };
    rc == 0
}

/// Adds or removes the startup entry. It points at this exe and starts hidden in the tray.
pub fn set_autostart(on: bool) -> bool {
    let (key, name) = (wide(RUN_KEY), wide(RUN_VALUE));
    unsafe {
        if on {
            let Ok(exe) = std::env::current_exe() else { return false };
            let value = wide(&format!("\"{}\" --background", exe.display()));
            RegSetKeyValueW(
                HKEY_CURRENT_USER,
                key.as_ptr(),
                name.as_ptr(),
                REG_SZ,
                value.as_ptr().cast(),
                (value.len() * 2) as u32,
            ) == 0
        } else {
            let rc = RegDeleteKeyValueW(HKEY_CURRENT_USER, key.as_ptr(), name.as_ptr());
            rc == 0 || rc == ERROR_FILE_NOT_FOUND
        }
    }
}

/// Starts `exe` as the next copy of the app after an update; it waits for this copy to exit.
pub fn start_new_copy(exe: &Path, background: bool) -> bool {
    let mut cmd = Command::new(exe);
    cmd.arg("--restarted");
    if background {
        cmd.arg("--background");
    }
    cmd.spawn().is_ok()
}

/// The user's Pictures folder as Windows knows it (it follows OneDrive or other redirection).
pub fn pictures_folder() -> Option<PathBuf> {
    use windows_sys::Win32::{System::Com::CoTaskMemFree, UI::Shell::{FOLDERID_Pictures, SHGetKnownFolderPath}};
    unsafe {
        let mut raw: *mut u16 = std::ptr::null_mut();
        let hr = SHGetKnownFolderPath(&FOLDERID_Pictures, 0, std::ptr::null_mut(), &mut raw);
        if hr != 0 || raw.is_null() {
            if !raw.is_null() {
                CoTaskMemFree(raw.cast());
            }
            return None;
        }
        let len = (0..).take_while(|&i| *raw.add(i) != 0).count();
        let path = String::from_utf16_lossy(std::slice::from_raw_parts(raw, len));
        CoTaskMemFree(raw.cast());
        (!path.is_empty()).then(|| PathBuf::from(path))
    }
}
