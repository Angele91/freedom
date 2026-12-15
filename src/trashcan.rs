//! The system trash: how much it holds and emptying it.

use crate::scan::{self, Progress};
use std::path::PathBuf;

/// What is in the trash. `None` when it cannot be read (on macOS the trash
/// needs Full Disk Access).
pub fn usage() -> Option<(u64, u64)> {
    #[cfg(target_os = "macos")]
    {
        let dir = PathBuf::from(std::env::var_os("HOME")?).join(".Trash");
        std::fs::read_dir(&dir).ok()?;
        let t = scan::scan(&dir, &Progress::default());
        Some((t.nodes[0].size, t.nodes[0].items))
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let base = std::env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")))?;
        let dir = base.join("Trash/files");
        if !dir.exists() {
            return Some((0, 0));
        }
        let t = scan::scan(&dir, &Progress::default());
        Some((t.nodes[0].size, t.nodes[0].items))
    }
    #[cfg(windows)]
    {
        let items = trash::os_limited::list().ok()?;
        let n = items.len() as u64;
        let bytes = items
            .iter()
            .filter_map(|i| match trash::os_limited::metadata(i).ok()?.size {
                trash::TrashItemSize::Bytes(b) => Some(b),
                trash::TrashItemSize::Entries(_) => None,
            })
            .sum();
        Some((bytes, n))
    }
}

/// The folder that holds trashed items, where there is a single one.
pub fn dir() -> Option<PathBuf> {
    #[cfg(target_os = "macos")]
    return Some(PathBuf::from(std::env::var_os("HOME")?).join(".Trash"));
    #[cfg(all(unix, not(target_os = "macos")))]
    return Some(
        std::env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")))?
            .join("Trash/files"),
    );
    #[cfg(windows)]
    None
}

/// Paths to delete to empty the trash, when they can be listed directly.
pub fn entries() -> Option<Vec<PathBuf>> {
    Some(std::fs::read_dir(dir()?).ok()?.flatten().map(|e| e.path()).collect())
}

/// Empty the trash through the system when it cannot be listed directly.
pub fn empty_via_system() -> Result<(), String> {
    #[cfg(target_os = "macos")]
    {
        let out = std::process::Command::new("osascript")
            .args(["-e", "tell application \"Finder\" to empty trash"])
            .output()
            .map_err(|e| e.to_string())?;
        if out.status.success() { Ok(()) } else { Err(String::from_utf8_lossy(&out.stderr).trim().to_string()) }
    }
    #[cfg(windows)]
    {
        let items = trash::os_limited::list().map_err(|e| e.to_string())?;
        trash::os_limited::purge_all(items).map_err(|e| e.to_string())
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        Err("trash folder not found".into())
    }
}
