//! Self-update from the project's GitHub releases.
//!
//! Once a day the app asks GitHub for the latest release. When it is newer than this copy, the
//! exe attached to it is downloaded next to the running one as `<name>.exe.new` and checked
//! against the SHA-256 digest GitHub publishes for the file. Only a file that matches is used.
//! Installing renames the running exe to `<name>.exe.old` (Windows allows renaming a running
//! program, though not overwriting it), moves the new file into its place and starts it. The new
//! copy deletes the `.old` file when it starts.

use std::{
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
    time::Duration,
};

use sha2::{Digest, Sha256};

const LATEST_RELEASE: &str = "https://api.github.com/repos/rohithvishaal/BetterBingWallpaper/releases/latest";
const ASSET_NAME: &str = "better-bing-wallpaper.exe";

/// This copy's version, from Cargo.toml.
pub fn current_version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

#[derive(Clone, Debug)]
pub struct Release {
    pub version: String,
    url: String,
    sha256: String,
    size: u64,
}

fn parse_version(v: &str) -> Option<(u64, u64, u64)> {
    let mut parts = v.trim().trim_start_matches(['v', 'V']).split('.').map(|p| {
        let digits: String = p.chars().take_while(char::is_ascii_digit).collect();
        digits.parse::<u64>().ok()
    });
    let major = parts.next()??;
    let minor = parts.next().flatten().unwrap_or(0);
    let patch = parts.next().flatten().unwrap_or(0);
    Some((major, minor, patch))
}

pub fn is_newer(candidate: &str, current: &str) -> bool {
    matches!((parse_version(candidate), parse_version(current)), (Some(a), Some(b)) if a > b)
}

/// False for a developer build (an exe inside a Cargo `target` folder), so a
/// build you are working on is never replaced by a release.
pub fn can_self_update() -> bool {
    let Ok(exe) = std::env::current_exe() else { return false };
    let parts: Vec<String> = exe.components().map(|c| c.as_os_str().to_string_lossy().to_lowercase()).collect();
    !parts.windows(2).any(|w| w[0] == "target" && (w[1] == "release" || w[1] == "debug"))
}

fn agent(timeout_secs: u64) -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(timeout_secs)))
        .user_agent(concat!("BetterBingWallpaper/", env!("CARGO_PKG_VERSION")))
        .build()
        .into()
}

/// Asks GitHub for the latest release. `Ok(None)` when this copy is already up to date.
pub fn check() -> Result<Option<Release>, String> {
    let url = LATEST_RELEASE;
    let mut resp = agent(20)
        .get(url)
        .header("Accept", "application/vnd.github+json")
        .call()
        .map_err(|e| e.to_string())?;
    let body = resp.body_mut().read_to_string().map_err(|e| e.to_string())?;
    let v: serde_json::Value = serde_json::from_str(&body).map_err(|e| e.to_string())?;

    let tag = v["tag_name"].as_str().ok_or("release has no tag")?;
    if !is_newer(tag, current_version()) {
        return Ok(None);
    }
    let asset = v["assets"]
        .as_array()
        .and_then(|a| a.iter().find(|x| x["name"].as_str() == Some(ASSET_NAME)))
        .ok_or("release has no exe attached")?;
    let url = asset["browser_download_url"].as_str().ok_or("asset has no download link")?;
    if !url.starts_with("https://github.com/") {
        return Err("unexpected download address".into());
    }
    // No checksum, no update: the digest is what proves the download is the published file.
    let sha256 = asset["digest"]
        .as_str()
        .and_then(|d| d.strip_prefix("sha256:"))
        .filter(|h| h.len() == 64)
        .ok_or("release does not publish a SHA-256 for the exe")?
        .to_lowercase();
    Ok(Some(Release {
        version: tag.trim_start_matches(['v', 'V']).to_string(),
        url: url.to_string(),
        sha256,
        size: asset["size"].as_u64().unwrap_or(0),
    }))
}

fn exe_path() -> Result<PathBuf, String> {
    std::env::current_exe().map_err(|e| e.to_string())
}

fn sibling(exe: &Path, suffix: &str) -> PathBuf {
    let name = exe.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    exe.with_file_name(format!("{name}{suffix}"))
}

/// Downloads the release's exe next to the running one and checks its SHA-256 and size.
/// Returns the path of the verified `.new` file.
pub fn download(release: &Release) -> Result<PathBuf, String> {
    let new = sibling(&exe_path()?, ".new");
    let result = (|| {
        let mut resp = agent(300).get(&release.url).call().map_err(|e| e.to_string())?;
        let mut file = fs::File::create(&new).map_err(|e| e.to_string())?;
        let mut reader = resp.body_mut().as_reader();
        let (mut hasher, mut buf, mut total) = (Sha256::new(), vec![0u8; 64 * 1024], 0u64);
        loop {
            let n = reader.read(&mut buf).map_err(|e| e.to_string())?;
            if n == 0 {
                break;
            }
            hasher.update(&buf[..n]);
            file.write_all(&buf[..n]).map_err(|e| e.to_string())?;
            total += n as u64;
        }
        file.sync_all().map_err(|e| e.to_string())?;
        let got: String = hasher.finalize().iter().map(|b| format!("{b:02x}")).collect();
        if got != release.sha256 {
            return Err("downloaded file does not match the published SHA-256".to_string());
        }
        if release.size != 0 && total != release.size {
            return Err("downloaded file has the wrong size".to_string());
        }
        Ok(())
    })();
    match result {
        Ok(()) => Ok(new),
        Err(e) => {
            let _ = fs::remove_file(&new);
            Err(e)
        }
    }
}

/// Swaps the verified `.new` file in for the running exe. Returns the exe path to start.
pub fn install(new: &Path) -> Result<PathBuf, String> {
    let exe = exe_path()?;
    let old = sibling(&exe, ".old");
    let _ = fs::remove_file(&old);
    rename_with_retry(&exe, &old).map_err(|e| format!("cannot move the running copy aside: {e}"))?;
    if let Err(e) = rename_with_retry(new, &exe) {
        let _ = rename_with_retry(&old, &exe); // put the working copy back
        return Err(format!("cannot put the new version in place: {e}"));
    }
    Ok(exe)
}

/// A rename that tries again for about 2 seconds. Antivirus scanners and the search indexer often
/// open a freshly written exe for a moment, and a rename fails while they hold it.
fn rename_with_retry(from: &Path, to: &Path) -> std::io::Result<()> {
    let mut tries = 0;
    loop {
        match fs::rename(from, to) {
            Ok(()) => return Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound || tries >= 10 => return Err(e),
            Err(_) => {
                tries += 1;
                std::thread::sleep(Duration::from_millis(200));
            }
        }
    }
}

/// Deletes what an earlier update left behind (`.old`, or a `.new` that was never installed).
pub fn clean_up() {
    let Ok(exe) = exe_path() else { return };
    let _ = fs::remove_file(sibling(&exe, ".old"));
    let _ = fs::remove_file(sibling(&exe, ".new"));
}
