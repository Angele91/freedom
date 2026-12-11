//! Read-only queries over a scanned [`Tree`]: treemap views, largest files,
//! reclaimable artifacts, ancestry, and volume information.

use crate::artifacts::KINDS;
use crate::scan::{Tree, NONE};
use std::cmp::Reverse;
use std::collections::BinaryHeap;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// A node of the treemap, identified by its absolute path so it stays
/// valid across index refreshes and process boundaries.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ViewNode {
    pub path: PathBuf,
    pub name: String,
    pub size: u64,
    pub items: u64,
    /// Bytes in the subtree that tools can rebuild.
    pub rec: u64,
    pub is_dir: bool,
    pub kind: u8,
    /// Aggregate of cut-off children or of a folder's small files.
    pub other: bool,
    pub children: Vec<ViewNode>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Entry {
    pub path: PathBuf,
    pub size: u64,
    pub kind: u8,
    pub is_dir: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct NodeInfo {
    pub name: String,
    pub path: PathBuf,
    pub size: u64,
    pub items: u64,
    pub is_dir: bool,
    pub kind: u8,
    /// From the scan root down to this node: (path, name).
    pub ancestors: Vec<(PathBuf, String)>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Volume {
    pub name: String,
    pub mount: String,
    pub total: u64,
    pub available: u64,
}

impl Volume {
    pub fn used(&self) -> u64 {
        self.total.saturating_sub(self.available)
    }
}

pub fn exists(t: &Tree, id: u32) -> bool {
    (id as usize) < t.nodes.len() && !t.nodes[id as usize].gone
}

pub fn view(t: &Tree, id: u32, depth: u8, max: usize) -> ViewNode {
    let n = &t.nodes[id as usize];
    let mut children = Vec::new();
    if depth > 0 && n.is_dir {
        let mut ids: Vec<u32> = t.children(id).collect();
        ids.sort_unstable_by(|a, b| t.nodes[*b as usize].size.cmp(&t.nodes[*a as usize].size));
        let cut = ids.len().min(max);
        for &c in &ids[..cut] {
            if t.nodes[c as usize].size == 0 {
                break;
            }
            children.push(view(t, c, depth - 1, (max / 2).max(6)));
        }
        let rest = &ids[cut..];
        let (size, items, rec) = rest.iter().fold((0, 0, 0), |(s, i, r), &c| {
            let n = &t.nodes[c as usize];
            (s + n.size, i + n.items, r + n.rec)
        });
        if size > 0 {
            children.push(ViewNode {
                path: t.path_of(id),
                name: format!("{} smaller", rest.len()),
                size,
                items,
                rec,
                is_dir: false,
                kind: 0,
                other: true,
                children: Vec::new(),
            });
        }
    }
    ViewNode {
        path: t.path_of(id),
        name: n.name.to_string(),
        size: n.size,
        items: n.items,
        rec: n.rec,
        is_dir: n.is_dir,
        kind: n.kind,
        other: n.group,
        children,
    }
}

pub fn info(t: &Tree, id: u32) -> NodeInfo {
    let n = &t.nodes[id as usize];
    let mut ancestors = Vec::new();
    let mut cur = id;
    while cur != NONE {
        let a = &t.nodes[cur as usize];
        ancestors.push((t.path_of(cur), a.name.to_string()));
        cur = a.parent;
    }
    ancestors.reverse();
    NodeInfo {
        name: n.name.to_string(),
        path: t.path_of(id),
        size: n.size,
        items: n.items,
        is_dir: n.is_dir,
        kind: n.kind,
        ancestors,
    }
}

fn entry(t: &Tree, id: u32) -> Entry {
    let n = &t.nodes[id as usize];
    Entry { path: t.path_of(id), size: n.size, kind: n.kind, is_dir: n.is_dir }
}

/// Largest single files anywhere under `id`.
pub fn top_files(t: &Tree, id: u32, limit: usize) -> Vec<Entry> {
    let mut heap: BinaryHeap<Reverse<(u64, u32)>> = BinaryHeap::with_capacity(limit + 1);
    let mut stack = vec![id];
    while let Some(cur) = stack.pop() {
        for c in t.children(cur) {
            let n = &t.nodes[c as usize];
            let floor = heap.peek().map(|r| r.0 .0).unwrap_or(0);
            if n.is_dir {
                if heap.len() < limit || n.size > floor {
                    stack.push(c);
                }
            } else if n.group {
                continue;
            } else if heap.len() < limit {
                heap.push(Reverse((n.size, c)));
            } else if n.size > floor {
                heap.pop();
                heap.push(Reverse((n.size, c)));
            }
        }
    }
    let mut v: Vec<_> = heap.into_iter().map(|Reverse((_, c))| entry(t, c)).collect();
    v.sort_unstable_by(|a, b| b.size.cmp(&a.size));
    v
}

/// Regenerable artifacts under `id`, outermost match only, largest first.
pub fn reclaimable(t: &Tree, id: u32, limit: usize) -> Vec<Entry> {
    let mut found = Vec::new();
    let mut stack = vec![id];
    while let Some(cur) = stack.pop() {
        let n = &t.nodes[cur as usize];
        if n.kind != 0 {
            if n.size > 0 {
                found.push(cur);
            }
            continue;
        }
        stack.extend(t.children(cur).filter(|&c| t.nodes[c as usize].is_dir));
    }
    found.sort_unstable_by(|a, b| t.nodes[*b as usize].size.cmp(&t.nodes[*a as usize].size));
    found.truncate(limit);
    found.into_iter().map(|c| entry(t, c)).collect()
}

pub fn kind_label(kind: u8) -> &'static str {
    KINDS.get(kind as usize).map(|k| k.label).unwrap_or("")
}

pub fn kind_regen(kind: u8) -> &'static str {
    KINDS.get(kind as usize).map(|k| k.regen).unwrap_or("")
}

fn to_volume(d: &sysinfo::Disk) -> Volume {
    Volume {
        name: d.name().to_string_lossy().into_owned(),
        mount: d.mount_point().to_string_lossy().into_owned(),
        total: d.total_space(),
        available: d.available_space(),
    }
}

/// Mounted volumes worth offering as scan targets.
pub fn volumes() -> Vec<Volume> {
    let Ok(disks) = sysinfo::Disks::new_with_refreshed_list() else { return Vec::new() };
    let mut out: Vec<Volume> = disks
        .iter()
        .filter(|d| {
            let m = d.mount_point().to_string_lossy();
            !(m.starts_with("/System/Volumes")
                || m.starts_with("/private/var/vm")
                || m.starts_with("/boot")
                || m.starts_with("/snap"))
        })
        .map(to_volume)
        .collect();
    out.sort_by(|a, b| a.mount.cmp(&b.mount));
    out.dedup_by(|a, b| a.mount == b.mount);
    out
}

/// The volume holding `path` (longest matching mount point).
pub fn volume_for(path: &str) -> Option<Volume> {
    let disks = sysinfo::Disks::new_with_refreshed_list().ok()?;
    disks
        .iter()
        .filter(|d| path.starts_with(&*d.mount_point().to_string_lossy()))
        .max_by_key(|d| d.mount_point().as_os_str().len())
        .map(to_volume)
}

/// "41.2 gb": decimal units, lowercase, one decimal.
pub fn bytes(n: u64) -> String {
    const U: [&str; 5] = ["b", "kb", "mb", "gb", "tb"];
    let mut v = n as f64;
    let mut i = 0;
    while v >= 1000.0 && i < U.len() - 1 {
        v /= 1000.0;
        i += 1;
    }
    if i == 0 { format!("{n} b") } else { format!("{v:.1} {}", U[i]) }
}

/// "1,284,112"
pub fn count(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::with_capacity(s.len() + s.len() / 3);
    for (i, ch) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

/// The node at `path`, walking down from the root by name.
pub fn find(t: &Tree, path: &std::path::Path) -> Option<u32> {
    let rel = path.strip_prefix(&t.root_path).ok()?;
    let mut cur = 0;
    for comp in rel.components() {
        let name = comp.as_os_str().to_string_lossy();
        cur = t.children(cur).find(|&c| *t.nodes[c as usize].name == *name)?;
    }
    Some(cur)
}

/// `id` and every ancestor up to the root, innermost first.
pub fn ancestors(t: &Tree, id: u32) -> Vec<u32> {
    let mut out = Vec::new();
    let mut cur = id;
    while cur != NONE && (cur as usize) < t.nodes.len() {
        out.push(cur);
        cur = t.nodes[cur as usize].parent;
    }
    out
}

/// The child of `under` that contains `id` (or `id` itself when it is one).
pub fn group_of(t: &Tree, id: u32, under: u32) -> Option<u32> {
    ancestors(t, id).into_iter().find(|&a| t.nodes[a as usize].parent == under)
}
