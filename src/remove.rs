//! Moving items to the trash or deleting them, on a background thread, with
//! progress the UI can poll. Nothing here blocks the UI thread.

use parking_lot::Mutex;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering::Relaxed};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Trash,
    Delete,
}

#[derive(Clone, Debug)]
pub struct Item {
    pub id: u32,
    pub path: PathBuf,
    pub size: u64,
    pub is_dir: bool,
}

#[derive(Default)]
pub struct Job {
    pub total_items: usize,
    pub total_bytes: u64,
    pub done_items: AtomicUsize,
    /// Bytes freed so far, including partial progress inside a folder
    /// that is being deleted permanently.
    pub freed: AtomicU64,
    pub current: Mutex<String>,
    pub cancel: AtomicBool,
    pub finished: AtomicBool,
    /// Ids removed successfully, for the tree to drop.
    pub removed: Mutex<Vec<u32>>,
    pub failed: Mutex<Vec<String>>,
}

/// Start removing `items` on a background thread and return the shared job.
pub fn start(items: Vec<Item>, mode: Mode) -> Arc<Job> {
    let job = Arc::new(Job {
        total_items: items.len(),
        total_bytes: items.iter().map(|i| i.size).sum(),
        ..Default::default()
    });
    let j = job.clone();
    std::thread::spawn(move || {
        for item in items {
            if j.cancel.load(Relaxed) {
                break;
            }
            *j.current.lock() = item.path.to_string_lossy().into_owned();
            let before = j.freed.load(Relaxed);
            let result = match mode {
                Mode::Trash => trash::delete(&item.path).map_err(|e| e.to_string()),
                Mode::Delete => delete_tree(&item.path, &j).map_err(|e| e.to_string()),
            };
            match result {
                Ok(()) => {
                    // Settle the byte count to the scanned size of the item.
                    j.freed.store(before + item.size, Relaxed);
                    j.removed.lock().push(item.id);
                }
                Err(e) => j.failed.lock().push(format!("{}: {e}", item.path.display())),
            }
            j.done_items.fetch_add(1, Relaxed);
        }
        j.current.lock().clear();
        j.finished.store(true, Relaxed);
    });
    job
}

/// Delete a file or folder bottom-up, counting freed bytes as it goes so the
/// progress moves inside large folders too. Stops early when cancelled.
fn delete_tree(path: &Path, job: &Job) -> std::io::Result<()> {
    let meta = fs::symlink_metadata(path)?;
    if !meta.is_dir() {
        let size = allocated(&meta);
        fs::remove_file(path)?;
        job.freed.fetch_add(size, Relaxed);
        return Ok(());
    }
    for entry in fs::read_dir(path)? {
        if job.cancel.load(Relaxed) {
            return Err(std::io::Error::other("cancelled"));
        }
        delete_tree(&entry?.path(), job)?;
    }
    fs::remove_dir(path)
}

#[cfg(unix)]
fn allocated(m: &fs::Metadata) -> u64 {
    use std::os::unix::fs::MetadataExt;
    m.blocks() * 512
}
#[cfg(not(unix))]
fn allocated(m: &fs::Metadata) -> u64 {
    m.len()
}
