//! Messages between the UI process and the engine process. One JSON object
//! per line on the engine's stdin (requests) and stdout (replies and events).
//! Everything is addressed by path, so nothing goes stale when the engine
//! swaps in a refreshed tree.

use crate::index::Saved;
use crate::model::{Entry, NodeInfo, ViewNode, Volume};
use crate::scan::Find;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::time::SystemTime;

#[derive(Debug, Serialize, Deserialize)]
pub struct Envelope<T> {
    /// Matches a reply to its request; 0 for events.
    pub id: u64,
    pub body: T,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum RemoveMode {
    Trash,
    Delete,
}

#[derive(Debug, Serialize, Deserialize)]
pub enum Request {
    /// Home folder, volumes, saved indexes and Full Disk Access.
    Hello,
    Volumes,
    Access,
    VolumeFor(PathBuf),
    /// Show `path`: from its saved index (refreshed in the background) or a
    /// fresh scan. `rescan` always scans.
    Open { path: PathBuf, rescan: bool },
    CancelScan,
    View(PathBuf),
    Info(PathBuf),
    /// Reclaimable folders and largest files under a folder.
    Lists(PathBuf),
    Remove { paths: Vec<PathBuf>, mode: RemoveMode },
    CancelRemove,
    /// What tools can rebuild under `root` (for the low-space monitor).
    Report(PathBuf),
    /// Size of the system trash.
    Trash,
    /// Permanently delete everything in the system trash.
    EmptyTrash,
}

#[derive(Debug, Serialize, Deserialize)]
pub enum Reply {
    Ok,
    Hello { home: Option<PathBuf>, volumes: Vec<Volume>, indexes: Vec<Saved>, access: bool },
    Volumes(Vec<Volume>),
    Access(bool),
    Volume(Option<Volume>),
    View(ViewNode),
    Info(NodeInfo),
    Lists { rec: Vec<Entry>, files: Vec<Entry> },
    Report { total: u64, top: Vec<(PathBuf, u64)> },
    /// Bytes and file count in the trash; `None` when it cannot be read.
    Trash(Option<(u64, u64)>),
    /// The path is not in the current tree (or nothing is open).
    Missing,
    Error(String),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Summary {
    pub root: PathBuf,
    pub size: u64,
    pub items: u64,
    pub errors: u64,
    pub elapsed_ms: u64,
    pub cancelled: bool,
    pub from_index: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ScanProgress {
    pub root: PathBuf,
    pub files: u64,
    pub dirs: u64,
    pub bytes: u64,
    pub rec: u64,
    pub errors: u64,
    pub current: String,
    pub finds: Vec<Find>,
    pub elapsed_ms: u64,
    /// The top two levels found so far, for the live map.
    pub live: Option<ViewNode>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JobProgress {
    pub mode: RemoveMode,
    /// This job is emptying the system trash.
    pub trash: bool,
    pub total_items: usize,
    pub total_bytes: u64,
    pub done_items: usize,
    pub freed: u64,
    pub current: String,
    pub stopping: bool,
}

#[derive(Debug, Serialize, Deserialize)]
pub enum Event {
    ScanStarted(PathBuf),
    Scan(ScanProgress),
    /// A tree is ready to browse (after a scan or an index load).
    Ready { summary: Summary, updated: SystemTime, indexes: Vec<Saved> },
    /// Background index refresh started / finished.
    Refreshing(bool),
    /// The tree changed (refresh or removal): re-query what is on screen.
    TreeChanged { updated: SystemTime, size: u64, items: u64 },
    Watching(bool),
    Job(JobProgress),
    JobDone { mode: RemoveMode, trash: bool, removed: usize, freed: u64, failed: Vec<String>, stopped: bool },
    Error(String),
}
