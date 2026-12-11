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
}

impl Progress {
    pub fn reset(&self) {
        self.files.store(0, Relaxed);
        self.dirs.store(0, Relaxed);
        self.bytes.store(0, Relaxed);
        self.errors.store(0, Relaxed);
        self.cancel.store(false, Relaxed);
        self.current.lock().clear();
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
    children: Vec<Temp>,
}

/// Files below this size are folded into one group node per folder (unless
/// the folder has only a few files), which keeps the tree small.
const SMALL: u64 = 1 << 20;
const KEEP_ALL_UNDER: usize = 16;

struct Ctx<'a> {
    progress: &'a Progress,
    classifier: Classifier,
    skip: Vec<PathBuf>,
    #[allow(dead_code)]
    root_dev: Option<u64>,
    hardlinks: Mutex<HashSet<(u64, u64)>>,
}

pub fn scan(root: &Path, progress: &Progress) -> Tree {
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

    let ctx = Ctx {
        progress,
        classifier: Classifier::new(),
        skip,
        root_dev: fs::metadata(root).ok().and_then(|m| dev_of(&m)),
        hardlinks: Mutex::new(HashSet::new()),
    };
    let name: Box<str> = root.to_string_lossy().into();
    let temp = scan_dir(root, name, &ctx, false);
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

fn scan_dir(path: &Path, name: Box<str>, ctx: &Ctx, in_artifact: bool) -> Temp {
    let kind = if in_artifact { 0 } else { ctx.classifier.classify(path, &name) };
    let inside = in_artifact || kind != 0;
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
                            files.push(Temp { name: ename, size, items: 1, kind: 0, is_dir: false, group: false, children: Vec::new() });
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

    let n = ctx.progress.dirs.fetch_add(1, Relaxed);
    if n % 97 == 0 {
        if let Some(mut cur) = ctx.progress.current.try_lock() {
            *cur = path.to_string_lossy().into_owned();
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
                children: Vec::new(),
            });
        }
    }

    let mut children: Vec<Temp> =
        subdirs.into_par_iter().map(|(p, n)| scan_dir(&p, n, ctx, inside)).collect();
    children.append(&mut files);
    let size = children.iter().map(|c| c.size).sum();
    let items = children.iter().map(|c| c.items).sum();
    Temp { name, size, items, kind, is_dir: true, group: false, children }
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
