pub mod artifacts;
pub mod scan;

use parking_lot::RwLock;
use scan::{Progress, Tree, NONE};
use serde::Serialize;
use std::collections::BinaryHeap;
use std::cmp::Reverse;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter, State};

#[derive(Default)]
struct AppState {
    tree: Arc<RwLock<Option<Tree>>>,
    progress: Arc<Progress>,
    scanning: Arc<AtomicBool>,
}

#[derive(Serialize, Clone)]
struct ProgressMsg {
    files: u64,
    dirs: u64,
    bytes: u64,
    errors: u64,
    current: String,
    elapsed_ms: u64,
}

#[derive(Serialize, Clone)]
struct DoneMsg {
    root: String,
    size: u64,
    items: u64,
    dirs: u64,
    errors: u64,
    elapsed_ms: u64,
    cancelled: bool,
}

#[derive(Serialize)]
struct ViewNode {
    id: u32,
    name: String,
    size: u64,
    items: u64,
    rec: u64,
    is_dir: bool,
    kind: u8,
    /// Aggregate of the smaller children that were cut off.
    other: bool,
    children: Vec<ViewNode>,
}

#[derive(Serialize)]
struct Entry {
    id: u32,
    path: String,
    size: u64,
    items: u64,
    is_dir: bool,
    kind: u8,
}

#[derive(Serialize)]
struct NodeInfo {
    id: u32,
    name: String,
    path: String,
    size: u64,
    items: u64,
    is_dir: bool,
    kind: u8,
    kind_label: String,
    kind_regen: String,
    ancestors: Vec<(u32, String)>,
}

#[derive(Serialize)]
struct Volume {
    name: String,
    mount: String,
    total: u64,
    available: u64,
}

#[derive(Serialize)]
struct RemoveResult {
    freed: u64,
    removed: u32,
    failed: Vec<String>,
}

type Res<T> = Result<T, String>;

#[tauri::command]
fn start_scan(app: AppHandle, state: State<AppState>, path: String) -> Res<()> {
    let root = PathBuf::from(&path);
    if !root.is_dir() {
        return Err(format!("not a folder: {path}"));
    }
    if state.scanning.swap(true, Relaxed) {
        return Err("a scan is already running".into());
    }
    state.progress.reset();
    let (progress, tree, scanning) = (state.progress.clone(), state.tree.clone(), state.scanning.clone());

    std::thread::spawn(move || {
        let start = Instant::now();
        let done = Arc::new(AtomicBool::new(false));
        // Progress emitter.
        {
            let (app, progress, done) = (app.clone(), progress.clone(), done.clone());
            std::thread::spawn(move || {
                while !done.load(Relaxed) {
                    let _ = app.emit("scan-progress", snapshot(&progress, start));
                    std::thread::sleep(Duration::from_millis(100));
                }
            });
        }
        let pool = rayon::ThreadPoolBuilder::new()
            .stack_size(16 * 1024 * 1024)
            .build()
            .expect("thread pool");
        let result = pool.install(|| scan::scan(&root, &progress));
        done.store(true, Relaxed);
        let msg = DoneMsg {
            root: root.to_string_lossy().into_owned(),
            size: result.nodes[0].size,
            items: result.nodes[0].items,
            dirs: progress.dirs.load(Relaxed),
            errors: progress.errors.load(Relaxed),
            elapsed_ms: start.elapsed().as_millis() as u64,
            cancelled: progress.cancel.load(Relaxed),
        };
        *tree.write() = Some(result);
        scanning.store(false, Relaxed);
        let _ = app.emit("scan-done", msg);
    });
    Ok(())
}

fn snapshot(p: &Progress, start: Instant) -> ProgressMsg {
    ProgressMsg {
        files: p.files.load(Relaxed),
        dirs: p.dirs.load(Relaxed),
        bytes: p.bytes.load(Relaxed),
        errors: p.errors.load(Relaxed),
        current: p.current.lock().clone(),
        elapsed_ms: start.elapsed().as_millis() as u64,
    }
}

#[tauri::command]
fn cancel_scan(state: State<AppState>) {
    state.progress.cancel.store(true, Relaxed);
}

fn with_tree<T>(state: &State<AppState>, f: impl FnOnce(&Tree) -> Res<T>) -> Res<T> {
    let guard = state.tree.read();
    let tree = guard.as_ref().ok_or("no scan yet")?;
    f(tree)
}

fn check(tree: &Tree, id: u32) -> Res<()> {
    if (id as usize) < tree.nodes.len() && !tree.nodes[id as usize].gone {
        Ok(())
    } else {
        Err("item no longer exists".into())
    }
}

#[tauri::command]
fn get_view(state: State<AppState>, id: u32, depth: u8, max_children: usize) -> Res<ViewNode> {
    with_tree(&state, |t| {
        check(t, id)?;
        Ok(build_view(t, id, depth, max_children))
    })
}

fn build_view(t: &Tree, id: u32, depth: u8, max: usize) -> ViewNode {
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
            children.push(build_view(t, c, depth - 1, (max / 2).max(6)));
        }
        let rest = &ids[cut..];
        let (rs, ri, rr) = rest.iter().fold((0, 0, 0), |(s, i, r), &c| {
            let n = &t.nodes[c as usize];
            (s + n.size, i + n.items, r + n.rec)
        });
        if rs > 0 {
            children.push(ViewNode {
                id,
                name: format!("{} smaller", rest.len()),
                size: rs,
                items: ri,
                rec: rr,
                is_dir: false,
                kind: 0,
                other: true,
                children: Vec::new(),
            });
        }
    }
    ViewNode {
        id,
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

#[tauri::command]
fn get_node(state: State<AppState>, id: u32) -> Res<NodeInfo> {
    with_tree(&state, |t| {
        check(t, id)?;
        let n = &t.nodes[id as usize];
        let mut ancestors = Vec::new();
        let mut cur = id;
        while cur != NONE {
            let a = &t.nodes[cur as usize];
            ancestors.push((cur, a.name.to_string()));
            cur = a.parent;
        }
        ancestors.reverse();
        let k = &artifacts::KINDS[n.kind as usize];
        Ok(NodeInfo {
            id,
            name: n.name.to_string(),
            path: t.path_of(id).to_string_lossy().into_owned(),
            size: n.size,
            items: n.items,
            is_dir: n.is_dir,
            kind: n.kind,
            kind_label: k.label.into(),
            kind_regen: k.regen.into(),
            ancestors,
        })
    })
}

fn entry(t: &Tree, id: u32) -> Entry {
    let n = &t.nodes[id as usize];
    Entry { id, path: t.rel_path(id), size: n.size, items: n.items, is_dir: n.is_dir, kind: n.kind }
}

/// Largest files anywhere under `id`.
#[tauri::command]
fn top_files(state: State<AppState>, id: u32, limit: usize) -> Res<Vec<Entry>> {
    with_tree(&state, |t| {
        check(t, id)?;
        let mut heap: BinaryHeap<Reverse<(u64, u32)>> = BinaryHeap::with_capacity(limit + 1);
        let mut stack = vec![id];
        while let Some(cur) = stack.pop() {
            for c in t.children(cur) {
                let n = &t.nodes[c as usize];
                if n.is_dir {
                    // Children are sorted, so a dir smaller than the current
                    // floor cannot contain a qualifying file.
                    if heap.len() < limit || n.size > heap.peek().unwrap().0 .0 {
                        stack.push(c);
                    }
                } else if n.group {
                    continue;
                } else if heap.len() < limit {
                    heap.push(Reverse((n.size, c)));
                } else if n.size > heap.peek().unwrap().0 .0 {
                    heap.pop();
                    heap.push(Reverse((n.size, c)));
                }
            }
        }
        let mut v: Vec<_> = heap.into_iter().map(|Reverse((_, c))| entry(t, c)).collect();
        v.sort_unstable_by(|a, b| b.size.cmp(&a.size));
        Ok(v)
    })
}

/// Regenerable artifacts under `id` (outermost match only).
#[tauri::command]
fn reclaimable(state: State<AppState>, id: u32, limit: usize) -> Res<Vec<Entry>> {
    with_tree(&state, |t| {
        check(t, id)?;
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
        Ok(found.into_iter().map(|c| entry(t, c)).collect())
    })
}

#[tauri::command]
fn kinds() -> Vec<(String, String)> {
    artifacts::KINDS.iter().map(|k| (k.label.to_string(), k.regen.to_string())).collect()
}

#[tauri::command]
fn home_dir() -> Option<String> {
    artifacts::home_dir().map(|p| p.to_string_lossy().into_owned())
}

#[tauri::command]
fn volumes() -> Vec<Volume> {
    let Ok(disks) = sysinfo::Disks::new_with_refreshed_list() else { return Vec::new() };
    let mut out: Vec<Volume> = disks
        .iter()
        .filter(|d| {
            let m = d.mount_point().to_string_lossy();
            !(m.starts_with("/System/Volumes") || m.starts_with("/private/var/vm") || m.starts_with("/boot") || m.starts_with("/snap"))
        })
        .map(|d| Volume {
            name: d.name().to_string_lossy().into_owned(),
            mount: d.mount_point().to_string_lossy().into_owned(),
            total: d.total_space(),
            available: d.available_space(),
        })
        .collect();
    out.sort_by(|a, b| a.mount.cmp(&b.mount));
    out.dedup_by(|a, b| a.mount == b.mount);
    out
}

/// The volume that holds `path` (longest matching mount point).
#[tauri::command]
fn volume_for(path: String) -> Option<Volume> {
    let disks = sysinfo::Disks::new_with_refreshed_list().ok()?;
    disks
        .iter()
        .filter(|d| path.starts_with(&*d.mount_point().to_string_lossy()))
        .max_by_key(|d| d.mount_point().as_os_str().len())
        .map(|d| Volume {
            name: d.name().to_string_lossy().into_owned(),
            mount: d.mount_point().to_string_lossy().into_owned(),
            total: d.total_space(),
            available: d.available_space(),
        })
}

#[tauri::command]
fn reveal(state: State<AppState>, id: u32) -> Res<()> {
    let path = with_tree(&state, |t| {
        check(t, id)?;
        Ok(t.path_of(id))
    })?;
    tauri_plugin_opener::reveal_item_in_dir(path).map_err(|e| e.to_string())
}

fn remove_nodes(state: &State<AppState>, ids: Vec<u32>, permanent: bool) -> Res<RemoveResult> {
    if state.scanning.load(Relaxed) {
        return Err("wait for the scan to finish".into());
    }
    let mut guard = state.tree.write();
    let tree = guard.as_mut().ok_or("no scan yet")?;
    let mut res = RemoveResult { freed: 0, removed: 0, failed: Vec::new() };
    for id in ids {
        if id == 0 || check(tree, id).is_err() || tree.nodes[id as usize].group {
            continue;
        }
        let path = tree.path_of(id);
        let n = &tree.nodes[id as usize];
        let outcome = if permanent {
            if n.is_dir { std::fs::remove_dir_all(&path) } else { std::fs::remove_file(&path) }
                .map_err(|e| e.to_string())
        } else {
            trash::delete(&path).map_err(|e| e.to_string())
        };
        match outcome {
            Ok(()) => {
                res.freed += n.size;
                res.removed += 1;
                tree.remove(id);
            }
            Err(e) => res.failed.push(format!("{}: {e}", path.display())),
        }
    }
    Ok(res)
}

#[tauri::command]
fn trash_items(state: State<AppState>, ids: Vec<u32>) -> Res<RemoveResult> {
    remove_nodes(&state, ids, false)
}

#[tauri::command]
fn delete_items(state: State<AppState>, ids: Vec<u32>) -> Res<RemoveResult> {
    remove_nodes(&state, ids, true)
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        .manage(AppState::default())
        .invoke_handler(tauri::generate_handler![
            start_scan,
            cancel_scan,
            get_view,
            get_node,
            top_files,
            reclaimable,
            kinds,
            home_dir,
            volumes,
            volume_for,
            reveal,
            trash_items,
            delete_items
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
