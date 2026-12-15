//! Parallel filesystem scanner. Walks a directory tree with rayon work
//! stealing, then flattens the result into a compact arena where every
//! node's children are contiguous and sorted by size (largest first).

use crate::artifacts::Classifier;
use parking_lot::Mutex;
use rayon::prelude::*;
use std::collections::{HashSet, VecDeque};
use std::fs::{self, Metadata};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};

pub const NONE: u32 = u32::MAX;

#[derive(Default)]
pub struct Progress {
    pub files: AtomicU64,
    pub dirs: AtomicU64,
    pub bytes: AtomicU64,
    pub errors: AtomicU64,
    pub current: Mutex<String>,
    pub cancel: AtomicBool,
    /// Bytes found inside regenerable artifacts so far.
    pub rec_bytes: AtomicU64,
    /// Largest folders completed so far (shallow folders and artifacts).
    pub finds: Mutex<Vec<Find>>,
    /// The top two levels of the tree as discovered so far, for the live map.
    pub live: Mutex<Live>,
}

/// One top-level entry of the live map and its children.
#[derive(Default, Clone)]
pub struct LiveDir {
    pub size: u64,
    pub rec: u64,
    pub kind: u8,
    pub is_dir: bool,
    pub children: std::collections::HashMap<Box<str>, LiveLeaf>,
}

#[derive(Default, Clone, Copy)]
pub struct LiveLeaf {
    pub size: u64,
    pub rec: u64,
    pub kind: u8,
    pub is_dir: bool,
}

pub type Live = std::collections::HashMap<Box<str>, LiveDir>;

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct Find {
    pub path: String,
    pub size: u64,
    pub kind: u8,
}

const MAX_FINDS: usize = 14;

impl Progress {
    pub fn reset(&self) {
        self.files.store(0, Relaxed);
        self.dirs.store(0, Relaxed);
        self.bytes.store(0, Relaxed);
        self.errors.store(0, Relaxed);
        self.cancel.store(false, Relaxed);
        self.current.lock().clear();
        self.rec_bytes.store(0, Relaxed);
        self.finds.lock().clear();
        self.live.lock().clear();
    }
}

pub struct Node {
    pub name: Box<str>,
    /// Bytes allocated on disk for the whole subtree.
    pub size: u64,
    /// Number of files in the subtree.
    pub items: u64,
    /// Bytes in the subtree that belong to regenerable artifacts.
    pub rec: u64,
    pub parent: u32,
    pub first: u32,
    pub count: u32,
    /// Artifact kind (index into `artifacts::KINDS`), 0 when none.
    pub kind: u8,
    pub is_dir: bool,
    /// Synthetic node grouping a folder's small files; not a real path.
    pub group: bool,
    /// Removed by the user (trashed or deleted) after the scan.
    pub gone: bool,
    /// Folder modification time (seconds); a change means entries were
    /// added, removed or renamed, so the folder must be read again.
    pub mtime: i64,
}

pub struct Tree {
    pub root_path: PathBuf,
    pub nodes: Vec<Node>,
}

struct Temp {
    name: Box<str>,
    size: u64,
    items: u64,
    kind: u8,
    is_dir: bool,
    group: bool,
    mtime: i64,
    children: Vec<Temp>,
}

/// Files below this size are folded into one group node per folder (unless
/// the folder has only a few files), which keeps the tree small.
const SMALL: u64 = 1 << 20;
const KEEP_ALL_UNDER: usize = 16;

struct Ctx<'a> {
    progress: &'a Progress,
    root: PathBuf,
    classifier: Classifier,
    skip: Vec<PathBuf>,
    #[allow(dead_code)]
    root_dev: Option<u64>,
    hardlinks: Mutex<HashSet<(u64, u64)>>,
}

fn make_ctx<'a>(root: &Path, progress: &'a Progress) -> Ctx<'a> {
    let mut skip = Vec::new();
    if cfg!(target_os = "macos") {
        // Firmlinks expose the data volume under "/" too; skip the aliases.
        skip.push(PathBuf::from("/System/Volumes"));
        skip.push(PathBuf::from("/Volumes"));
        skip.push(PathBuf::from("/dev"));
    }
    if cfg!(target_os = "linux") {
        for p in ["/proc", "/sys", "/dev", "/run"] {
            skip.push(PathBuf::from(p));
        }
    }
    skip.retain(|p| p != root);
    Ctx {
        progress,
        root: root.to_path_buf(),
        classifier: Classifier::new(),
        skip,
        root_dev: fs::metadata(root).ok().and_then(|m| dev_of(&m)),
        hardlinks: Mutex::new(HashSet::new()),
    }
}

/// Full scan of `root`.
pub fn scan(root: &Path, progress: &Progress) -> Tree {
    let ctx = make_ctx(root, progress);
    let name: Box<str> = root.to_string_lossy().into();
    let temp = scan_dir(root, name, &ctx, false, 0);
    finish(root, temp)
}

/// What a refresh has to read from disk again.
#[derive(Default)]
pub struct Changes {
    /// Folders whose own entries changed.
    pub dirty: HashSet<PathBuf>,
    /// Folders to scan again from top to bottom. Their parent must be dirty.
    pub rescan: HashSet<PathBuf>,
    /// Compare every folder's modification time with the saved one.
    pub check_mtimes: bool,
}

/// Rebuild `old` reading from disk only what changed.
///
/// A folder is read again when it is in `dirty` or, with `check_mtimes`,
/// when its modification time differs from the saved one. Everything else is
/// reused from `old`. Without `check_mtimes`, subtrees that contain no dirty
/// path are reused without touching the disk at all (the watcher's case).
pub fn refresh(old: &Tree, changes: &Changes, progress: &Progress) -> Tree {
    let root = old.root_path.clone();
    let ctx = make_ctx(&root, progress);
    let name = old.nodes[0].name.clone();
    let temp = refresh_dir(old, 0, &root, name.clone(), &ctx, false, 0, changes).unwrap_or(Temp {
        name,
        size: 0,
        items: 0,
        kind: 0,
        is_dir: true,
        group: false,
        mtime: 0,
        children: Vec::new(),
    });
    finish(&root, temp)
}

#[allow(clippy::too_many_arguments)]
fn refresh_dir(
    old: &Tree,
    id: u32,
    path: &Path,
    name: Box<str>,
    ctx: &Ctx,
    in_artifact: bool,
    depth: u32,
    changes: &Changes,
) -> Option<Temp> {
    let Changes { dirty, rescan, check_mtimes } = changes;
    let check_mtimes = *check_mtimes;
    if ctx.progress.cancel.load(Relaxed) {
        return Some(to_temp(old, id));
    }
    let touched = dirty.contains(path);
    if !check_mtimes && !touched && !dirty.iter().any(|d| d.starts_with(path)) {
        return Some(to_temp(old, id));
    }
    let meta = fs::symlink_metadata(path).ok()?;
    if !meta.is_dir() {
        return None;
    }
    let mtime = mtime_of(&meta);
    let node = &old.nodes[id as usize];
    let reread = touched || (check_mtimes && mtime != node.mtime);
    let kind = if in_artifact { 0 } else { node.kind };
    let inside = in_artifact || kind != 0;

    let old_dirs: std::collections::HashMap<&str, u32> = old
        .children(id)
        .filter(|&c| old.nodes[c as usize].is_dir)
        .map(|c| (&*old.nodes[c as usize].name, c))
        .collect();
    let (mut files, subdirs) = if reread {
        read_entries(path, ctx, inside)
    } else {
        let files = old.children(id).filter(|&c| !old.nodes[c as usize].is_dir).map(|c| to_temp(old, c)).collect();
        let dirs = old_dirs.keys().map(|n| (path.join(n), Box::<str>::from(*n))).collect();
        (files, dirs)
    };
    ctx.progress.dirs.fetch_add(1, Relaxed);

    let mut children: Vec<Temp> = subdirs
        .into_par_iter()
        .filter_map(|(p, n)| match old_dirs.get(&*n) {
            Some(&oid) if !rescan.contains(&p) => refresh_dir(old, oid, &p, n, ctx, inside, depth + 1, changes),
            _ => Some(scan_dir(&p, n, ctx, inside, depth + 1)),
        })
        .collect();
    children.append(&mut files);
    let size = children.iter().map(|c| c.size).sum();
    let items = children.iter().map(|c| c.items).sum();
    Some(Temp { name, size, items, kind, is_dir: true, group: false, mtime, children })
}

/// Copy a subtree of `t` back into scan form.
fn to_temp(t: &Tree, id: u32) -> Temp {
    let n = &t.nodes[id as usize];
    Temp {
        name: n.name.clone(),
        size: n.size,
        items: n.items,
        kind: n.kind,
        is_dir: n.is_dir,
        group: n.group,
        mtime: n.mtime,
        children: t.children(id).map(|c| to_temp(t, c)).collect(),
    }
}

fn finish(root: &Path, temp: Temp) -> Tree {
    let mut nodes = flatten(temp);
    // Children always come after their parent, so a reverse pass rolls
    // reclaimable bytes up the tree.
    for i in (0..nodes.len()).rev() {
        if nodes[i].kind != 0 {
            nodes[i].rec = nodes[i].size;
        }
        let (p, r) = (nodes[i].parent, nodes[i].rec);
        if p != NONE {
            nodes[p as usize].rec += r;
        }
    }
    Tree { root_path: root.to_path_buf(), nodes }
}

fn scan_dir(path: &Path, name: Box<str>, ctx: &Ctx, in_artifact: bool, depth: u32) -> Temp {
    let kind = if in_artifact { 0 } else { ctx.classifier.classify(path, &name) };
    let inside = in_artifact || kind != 0;
    let mtime = fs::symlink_metadata(path).map(|m| mtime_of(&m)).unwrap_or(0);
    let (mut files, subdirs) = read_entries(path, ctx, inside);
    live_add(ctx, path, depth, &files, kind, inside);

    let n = ctx.progress.dirs.fetch_add(1, Relaxed);
    if n % 97 == 0 {
        if let Some(mut cur) = ctx.progress.current.try_lock() {
            *cur = path.to_string_lossy().into_owned();
        }
    }

    let mut children: Vec<Temp> =
        subdirs.into_par_iter().map(|(p, n)| scan_dir(&p, n, ctx, inside, depth + 1)).collect();
    children.append(&mut files);
    let size = children.iter().map(|c| c.size).sum();
    let items = children.iter().map(|c| c.items).sum();
    if (depth == 1 || depth == 2 || kind != 0) && depth > 0 {
        record_find(ctx, path, size, kind);
    }
    Temp { name, size, items, kind, is_dir: true, group: false, mtime, children }
}

/// Add a folder's own files to the live map, under its top-level ancestor
/// and second-level ancestor, so the map grows as the scan goes.
fn live_add(ctx: &Ctx, path: &Path, depth: u32, files: &[Temp], kind: u8, inside: bool) {
    let bytes: u64 = files.iter().map(|f| f.size).sum();
    let mut live = ctx.progress.live.lock();
    if depth == 0 {
        for f in files {
            let e = live.entry(f.name.clone()).or_default();
            e.size = f.size;
        }
        return;
    }
    let rel = path.strip_prefix(&ctx.root).unwrap_or(path);
    let mut comps = rel.components().map(|c| Box::<str>::from(c.as_os_str().to_string_lossy()));
    let Some(top) = comps.next() else { return };
    let e = live.entry(top).or_default();
    e.is_dir = true;
    e.size += bytes;
    if inside {
        e.rec += bytes;
    }
    if depth == 1 {
        if kind != 0 {
            e.kind = kind;
        }
        if bytes > 0 {
            let c = e.children.entry("files".into()).or_default();
            c.size += bytes;
            if inside {
                c.rec += bytes;
            }
        }
        return;
    }
    let Some(second) = comps.next() else { return };
    let c = e.children.entry(second).or_default();
    c.is_dir = true;
    c.size += bytes;
    if inside {
        c.rec += bytes;
    }
    if depth == 2 && kind != 0 {
        c.kind = kind;
    }
}

/// Read one folder: its files (small ones folded into a group) and the
/// subfolders still to visit.
fn read_entries(path: &Path, ctx: &Ctx, inside: bool) -> (Vec<Temp>, Vec<(PathBuf, Box<str>)>) {
    let mut files: Vec<Temp> = Vec::new();
    let mut subdirs: Vec<(PathBuf, Box<str>)> = Vec::new();
    match fs::read_dir(path) {
        Ok(rd) => {
            for entry in rd.flatten() {
                if ctx.progress.cancel.load(Relaxed) {
                    break;
                }
                let Ok(ft) = entry.file_type() else {
                    ctx.progress.errors.fetch_add(1, Relaxed);
                    continue;
                };
                if ft.is_symlink() {
                    continue;
                }
                let ename: Box<str> = entry.file_name().to_string_lossy().into();
                if ft.is_dir() {
                    let p = entry.path();
                    if ctx.skip.iter().any(|s| s == &p) || crosses_device(&p, ctx) {
                        continue;
                    }
                    subdirs.push((p, ename));
                } else {
                    match entry.metadata() {
                        Ok(m) => {
                            if is_duplicate_link(&m, ctx) {
                                continue;
                            }
                            let size = allocated(&m);
                            ctx.progress.files.fetch_add(1, Relaxed);
                            ctx.progress.bytes.fetch_add(size, Relaxed);
                            if inside {
                                ctx.progress.rec_bytes.fetch_add(size, Relaxed);
                            }
                            files.push(Temp {
                                name: ename,
                                size,
                                items: 1,
                                kind: 0,
                                is_dir: false,
                                group: false,
                                mtime: 0,
                                children: Vec::new(),
                            });
                        }
                        Err(_) => {
                            ctx.progress.errors.fetch_add(1, Relaxed);
                        }
                    }
                }
            }
        }
        Err(_) => {
            ctx.progress.errors.fetch_add(1, Relaxed);
        }
    }
    if files.len() > KEEP_ALL_UNDER {
        let (big, small): (Vec<Temp>, Vec<Temp>) = files.into_iter().partition(|f| f.size >= SMALL);
        files = big;
        if !small.is_empty() {
            let size = small.iter().map(|f| f.size).sum();
            let n = small.len() as u64;
            files.push(Temp {
                name: format!("{n} small files").into(),
                size,
                items: n,
                kind: 0,
                is_dir: false,
                group: true,
                mtime: 0,
                children: Vec::new(),
            });
        }
    }
    (files, subdirs)
}

/// Keep the largest completed folders for the live scan view. A folder that
/// is almost all one child replaces that child, so the list never shows both
/// "X.app" and "X.app/Contents".
fn record_find(ctx: &Ctx, path: &Path, size: u64, kind: u8) {
    let mut finds = ctx.progress.finds.lock();
    if finds.len() >= MAX_FINDS && finds.last().is_some_and(|f| f.size >= size) {
        return;
    }
    let rel = path.strip_prefix(&ctx.root).unwrap_or(path).to_string_lossy().into_owned();
    let prefix = format!("{rel}/");
    finds.retain(|f| !(f.path.starts_with(&prefix) && f.size * 10 >= size * 9));
    finds.push(Find { path: rel, size, kind });
    finds.sort_unstable_by(|a, b| b.size.cmp(&a.size));
    finds.truncate(MAX_FINDS);
}

fn flatten(root: Temp) -> Vec<Node> {
    let mut nodes = Vec::with_capacity(root.items as usize + 1024);
    let mut queue: VecDeque<(Temp, u32)> = VecDeque::new();
    let push = |nodes: &mut Vec<Node>, t: &mut Temp, parent: u32| {
        nodes.push(Node {
            name: std::mem::take(&mut t.name),
            size: t.size,
            items: t.items,
            rec: 0,
            parent,
            first: 0,
            count: 0,
            kind: t.kind,
            is_dir: t.is_dir,
            group: t.group,
            gone: false,
            mtime: t.mtime,
        });
        (nodes.len() - 1) as u32
    };
    let mut root = root;
    let idx = push(&mut nodes, &mut root, NONE);
    queue.push_back((root, idx));
    while let Some((mut t, idx)) = queue.pop_front() {
        t.children.sort_unstable_by(|a, b| b.size.cmp(&a.size));
        nodes[idx as usize].first = nodes.len() as u32;
        nodes[idx as usize].count = t.children.len() as u32;
        for mut c in t.children {
            let ci = push(&mut nodes, &mut c, idx);
            if !c.children.is_empty() {
                queue.push_back((c, ci));
            }
        }
    }
    nodes
}

impl Tree {
    pub fn path_of(&self, id: u32) -> PathBuf {
        let mut parts = Vec::new();
        let mut cur = id;
        if self.nodes[cur as usize].group {
            cur = self.nodes[cur as usize].parent;
        }
        while cur != 0 && cur != NONE {
            let n = &self.nodes[cur as usize];
            parts.push(&*n.name);
            cur = n.parent;
        }
        let mut p = self.root_path.clone();
        for part in parts.iter().rev() {
            p.push(part);
        }
        p
    }

    /// Path relative to the scan root, '/'-separated, for display.
    pub fn rel_path(&self, id: u32) -> String {
        let mut parts = Vec::new();
        let mut cur = id;
        while cur != 0 && cur != NONE {
            let n = &self.nodes[cur as usize];
            parts.push(&*n.name);
            cur = n.parent;
        }
        parts.reverse();
        parts.join("/")
    }

    pub fn children(&self, id: u32) -> impl Iterator<Item = u32> + '_ {
        let n = &self.nodes[id as usize];
        (n.first..n.first + n.count).filter(|&c| !self.nodes[c as usize].gone)
    }

    /// Mark a node removed and subtract its size from every ancestor.
    pub fn remove(&mut self, id: u32) {
        if id == 0 || self.nodes[id as usize].gone {
            return;
        }
        let n = &self.nodes[id as usize];
        let (size, items, rec) = (n.size, n.items, n.rec);
        self.nodes[id as usize].gone = true;
        let mut cur = self.nodes[id as usize].parent;
        while cur != NONE {
            let n = &mut self.nodes[cur as usize];
            n.size = n.size.saturating_sub(size);
            n.items = n.items.saturating_sub(items);
            n.rec = n.rec.saturating_sub(rec);
            cur = n.parent;
        }
    }
}

#[cfg(unix)]
fn allocated(m: &Metadata) -> u64 {
    use std::os::unix::fs::MetadataExt;
    m.blocks() * 512
}
#[cfg(not(unix))]
fn allocated(m: &Metadata) -> u64 {
    m.len()
}

fn mtime_of(m: &Metadata) -> i64 {
    m.modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

#[cfg(unix)]
fn dev_of(m: &Metadata) -> Option<u64> {
    use std::os::unix::fs::MetadataExt;
    Some(m.dev())
}
#[cfg(not(unix))]
fn dev_of(_: &Metadata) -> Option<u64> {
    None
}

/// Stay on one filesystem (Linux). macOS uses the skip list instead because
/// firmlinked folders such as /Users report the data volume's device.
fn crosses_device(p: &Path, ctx: &Ctx) -> bool {
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        if let (Some(root), Ok(m)) = (ctx.root_dev, fs::symlink_metadata(p)) {
            return dev_of(&m) != Some(root);
        }
    }
    let _ = (p, ctx);
    false
}

/// Count a file with several hard links only once.
#[cfg(unix)]
fn is_duplicate_link(m: &Metadata, ctx: &Ctx) -> bool {
    use std::os::unix::fs::MetadataExt;
    m.nlink() > 1 && !ctx.hardlinks.lock().insert((m.dev(), m.ino()))
}
#[cfg(not(unix))]
fn is_duplicate_link(_: &Metadata, _: &Ctx) -> bool {
    false
}
