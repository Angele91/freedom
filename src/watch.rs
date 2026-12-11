//! Watches a scanned root for changes (FSEvents, inotify, ReadDirectoryChanges
//! through the `notify` crate) and collects the folders that need re-reading.

use notify::{RecommendedWatcher, RecursiveMode, Watcher};
use parking_lot::Mutex;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

#[derive(Default)]
pub struct Dirty {
    /// Folders whose entries or files changed since the last refresh.
    pub dirs: HashSet<PathBuf>,
    pub last_event: Option<Instant>,
}

pub struct Watch {
    _watcher: RecommendedWatcher,
    pub dirty: Arc<Mutex<Dirty>>,
}

impl Watch {
    /// Start watching `root`. Changes inside `ignore` (the index cache) are
    /// dropped so saving an index never triggers a refresh.
    pub fn start(root: &Path, ignore: Option<PathBuf>) -> notify::Result<Self> {
        let dirty = Arc::new(Mutex::new(Dirty::default()));
        let sink = dirty.clone();
        let root_owned = root.to_path_buf();
        let mut watcher = notify::recommended_watcher(move |res: notify::Result<notify::Event>| {
            let Ok(event) = res else { return };
            if event.kind.is_access() {
                return;
            }
            let mut d = sink.lock();
            for p in event.paths {
                if ignore.as_ref().is_some_and(|i| p.starts_with(i)) || !p.starts_with(&root_owned) {
                    continue;
                }
                // The parent folder is the one whose listing or files changed.
                let dir = if p == root_owned { p } else { p.parent().map(Path::to_path_buf).unwrap_or(p) };
                d.dirs.insert(dir);
                d.last_event = Some(Instant::now());
            }
        })?;
        watcher.watch(root, RecursiveMode::Recursive)?;
        Ok(Self { _watcher: watcher, dirty })
    }

    /// Take the pending folders once changes have settled for `quiet`.
    pub fn take_settled(&self, quiet: std::time::Duration) -> Option<HashSet<PathBuf>> {
        let mut d = self.dirty.lock();
        let settled = d.last_event.is_some_and(|t| t.elapsed() >= quiet);
        if settled && !d.dirs.is_empty() {
            d.last_event = None;
            Some(std::mem::take(&mut d.dirs))
        } else {
            None
        }
    }
}
