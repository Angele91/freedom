//! Full Disk Access (macOS). Granted once in System Settings, it is kept by
//! the system and replaces the folder-by-folder prompts (Desktop, Documents,
//! Downloads, other apps' data). Apps cannot grant it to themselves.

use std::path::PathBuf;

/// True when the app can read a folder that only Full Disk Access unlocks.
/// Always true off macOS, where no such gate exists.
pub fn has_full_disk_access() -> bool {
    if !cfg!(target_os = "macos") {
        return true;
    }
    let Some(home) = std::env::var_os("HOME").map(PathBuf::from) else { return true };
    // The user's TCC database: readable only with Full Disk Access.
    let probe = home.join("Library/Application Support/com.apple.TCC/TCC.db");
    match std::fs::File::open(&probe) {
        Ok(_) => true,
        Err(e) => e.kind() == std::io::ErrorKind::NotFound,
    }
}

/// The System Settings pane where Full Disk Access is granted.
pub const SETTINGS_URL: &str = "x-apple.systempreferences:com.apple.preference.security?Privacy_AllFiles";
