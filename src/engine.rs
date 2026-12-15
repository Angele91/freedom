//! The engine process: owns the scanned tree, the saved index, the file
//! watcher and removals. The UI process talks to it over stdin/stdout (see
//! [`crate::proto`]), so no scan, query or deletion ever runs on the UI's
//! threads. Every request is handled on its own thread; replies and events
//! share one locked writer.

use crate::index;
use crate::model::{self, ViewNode};
use crate::proto::*;
use crate::remove::{self, Item, Mode};
use crate::scan::{self, Changes, Live, Progress, Tree};
use crate::watch::Watch;
use parking_lot::{Mutex, RwLock};
use serde::Serialize;
use std::collections::HashSet;
use std::io::{BufRead, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::time::{Duration, Instant, SystemTime};

const PROGRESS_EVERY: Duration = Duration::from_millis(100);
/// How often the tree on screen follows a running removal.
const TREE_EVERY: Duration = Duration::from_millis(500);
/// How long the file system must stay quiet before a watcher refresh.
const SETTLE: Duration = Duration::from_secs(3);
/// Minimum gap between watcher refreshes, so busy roots stay cheap.
const MIN_REFRESH_GAP: Duration = Duration::from_secs(30);

struct Engine {
    out: Mutex<BufWriter<std::io::Stdout>>,
    tree: RwLock<Option<Tree>>,
    /// Bumped by every Open; stale scans and refreshes drop their result.
    generation: AtomicU64,
    progress: Mutex<Arc<Progress>>,
    scanning: AtomicBool,
    refreshing: AtomicBool,
    last_refresh: Mutex<Instant>,
    /// The running refresh, so a removal can stop it.
    refresh_progress: Mutex<Arc<Progress>>,
    /// Changes to read as soon as nothing else runs.
    queued: Mutex<Option<Changes>>,
    /// Held while the index is written: one writer at a time.
    saving: Mutex<()>,
    watch: Mutex<Option<Watch>>,
    job: Mutex<Option<Arc<remove::Job>>>,
}

pub fn run() {
    let e = Arc::new(Engine {
        out: Mutex::new(BufWriter::new(std::io::stdout())),
        tree: RwLock::new(None),
        generation: AtomicU64::new(0),
        progress: Mutex::new(Arc::new(Progress::default())),
        scanning: AtomicBool::new(false),
        refreshing: AtomicBool::new(false),
        last_refresh: Mutex::new(Instant::now()),
        refresh_progress: Mutex::new(Arc::new(Progress::default())),
        queued: Mutex::new(None),
        saving: Mutex::new(()),
        watch: Mutex::new(None),
        job: Mutex::new(None),
    });
    {
        let e = e.clone();
        std::thread::spawn(move || watcher_loop(&e));
    }
    let stdin = std::io::stdin();
    for line in stdin.lock().lines() {
        let Ok(line) = line else { break };
        let Ok(env) = serde_json::from_str::<Envelope<Request>>(&line) else { continue };
        let e = e.clone();
        std::thread::spawn(move || {
            let reply = handle(&e, env.body);
            e.send(env.id, &reply);
        });
    }
    // The UI closed our stdin: it is gone, so are we.
    std::process::exit(0);
}

impl Engine {
    fn send<T: Serialize>(&self, id: u64, body: &T) {
        let Ok(json) = serde_json::to_string(&Envelope { id, body }) else { return };
        let mut out = self.out.lock();
        let _ = writeln!(out, "{json}");
        let _ = out.flush();
    }

    fn event(&self, ev: Event) {
        self.send(0, &ev);
    }

    fn queue(&self, changes: Changes) {
        let mut queued = self.queued.lock();
        let q = queued.get_or_insert_default();
        q.dirty.extend(changes.dirty);
        q.rescan.extend(changes.rescan);
        q.check_mtimes |= changes.check_mtimes;
    }

    fn save_index(&self) {
        let _one = self.saving.lock();
        if let Some(t) = self.tree.read().as_ref() {
            let _ = index::save(t);
        }
    }

    fn with_node<T>(&self, path: &Path, f: impl FnOnce(&Tree, u32) -> T) -> Option<T> {
        let guard = self.tree.read();
        let t = guard.as_ref()?;
        let id = model::find(t, path)?;
        model::exists(t, id).then(|| f(t, id))
    }
}

fn handle(e: &Arc<Engine>, req: Request) -> Reply {
    match req {
        Request::Hello => Reply::Hello {
            home: crate::artifacts::home_dir(),
            volumes: model::volumes(),
            indexes: index::list(),
            access: crate::access::has_full_disk_access(),
        },
        Request::Volumes => Reply::Volumes(model::volumes()),
        Request::Access => Reply::Access(crate::access::has_full_disk_access()),
        Request::VolumeFor(p) => Reply::Volume(model::volume_for(&p.to_string_lossy())),
        Request::Open { path, rescan } => {
            open(e, path, rescan);
            Reply::Ok
        }
        Request::CancelScan => {
            e.progress.lock().cancel.store(true, Relaxed);
            Reply::Ok
        }
        Request::View(p) => e.with_node(&p, |t, id| Reply::View(model::view(t, id, 2, 40))).unwrap_or(Reply::Missing),
        Request::Info(p) => e.with_node(&p, |t, id| Reply::Info(model::info(t, id))).unwrap_or(Reply::Missing),
        Request::Lists(p) => e
            .with_node(&p, |t, id| Reply::Lists { rec: model::reclaimable(t, id, 300), files: model::top_files(t, id, 60) })
            .unwrap_or(Reply::Missing),
        Request::Remove { paths, mode } => remove_paths(e, paths, mode),
        Request::CancelRemove => {
            if let Some(j) = e.job.lock().as_ref() {
                j.cancel.store(true, Relaxed);
            }
            Reply::Ok
        }
        Request::Report(root) => report(e, &root),
        Request::Trash => Reply::Trash(crate::trashcan::usage()),
        Request::EmptyTrash => empty_trash(e),
    }
}

// ---------- opening, scanning, refreshing ----------

fn open(e: &Arc<Engine>, path: PathBuf, rescan: bool) {
    if !path.is_dir() {
        e.event(Event::Error(format!("not a folder: {}", path.display())));
        return;
    }
    let generation = e.generation.fetch_add(1, Relaxed) + 1;
    // Stop a scan that is still running for the previous target.
    e.progress.lock().cancel.store(true, Relaxed);
    *e.watch.lock() = None;
    *e.queued.lock() = None;
    // The stopped scan returns without clearing this.
    e.scanning.store(false, Relaxed);

    if !rescan {
        if let Some((tree, saved)) = index::load(&path) {
            if e.generation.load(Relaxed) != generation {
                return;
            }
            let summary = Summary {
                root: path.clone(),
                size: tree.nodes[0].size,
                items: tree.nodes[0].items,
                errors: 0,
                elapsed_ms: 0,
                cancelled: false,
                from_index: true,
            };
            *e.tree.write() = Some(tree);
            e.event(Event::Ready { summary, updated: saved.saved_at, indexes: index::list() });
            start_watch(e, &path);
            // Bring the saved index up to date: only changed folders are read.
            refresh(e, generation, Changes { check_mtimes: true, ..Default::default() });
            return;
        }
    }

    let progress = Arc::new(Progress::default());
    *e.progress.lock() = progress.clone();
    e.scanning.store(true, Relaxed);
    e.event(Event::ScanStarted(path.clone()));
    let started = Instant::now();

    // Progress events while the scan runs.
    {
        let (e, progress, root) = (e.clone(), progress.clone(), path.clone());
        std::thread::spawn(move || {
            while e.scanning.load(Relaxed) && e.generation.load(Relaxed) == generation {
                e.event(Event::Scan(snapshot(&root, &progress, started)));
                std::thread::sleep(PROGRESS_EVERY);
            }
        });
    }

    let pool = rayon::ThreadPoolBuilder::new().stack_size(16 << 20).build().expect("thread pool");
    let tree = pool.install(|| scan::scan(&path, &progress));
    if e.generation.load(Relaxed) != generation {
        return; // another target was opened meanwhile
    }
    e.scanning.store(false, Relaxed);
    let cancelled = progress.cancel.load(Relaxed);
    let summary = Summary {
        root: path.clone(),
        size: tree.nodes[0].size,
        items: tree.nodes[0].items,
        errors: progress.errors.load(Relaxed),
        elapsed_ms: started.elapsed().as_millis() as u64,
        cancelled,
        from_index: false,
    };
    if !cancelled {
        let _ = index::save(&tree);
    }
    *e.tree.write() = Some(tree);
    e.event(Event::Ready { summary, updated: SystemTime::now(), indexes: index::list() });
    start_watch(e, &path);
}

fn snapshot(root: &Path, p: &Progress, started: Instant) -> ScanProgress {
    ScanProgress {
        root: root.to_path_buf(),
        files: p.files.load(Relaxed),
        dirs: p.dirs.load(Relaxed),
        bytes: p.bytes.load(Relaxed),
        rec: p.rec_bytes.load(Relaxed),
        errors: p.errors.load(Relaxed),
        current: p.current.lock().clone(),
        finds: p.finds.lock().clone(),
        elapsed_ms: started.elapsed().as_millis() as u64,
        live: Some(live_view(root, &p.live.lock())),
    }
}

/// The scanner's live map as a view the treemap can draw.
fn live_view(root: &Path, live: &Live) -> ViewNode {
    let mut tops: Vec<ViewNode> = live
        .iter()
        .filter(|(_, d)| d.size > 0)
        .map(|(name, d)| {
            let top = root.join(&**name);
            let mut kids: Vec<ViewNode> = d
                .children
                .iter()
                .filter(|(_, c)| c.size > 0)
                .map(|(n, c)| ViewNode {
                    path: top.join(&**n),
                    name: n.to_string(),
                    size: c.size,
                    items: 0,
                    rec: c.rec,
                    is_dir: c.is_dir,
                    kind: c.kind,
                    other: false,
                    children: Vec::new(),
                })
                .collect();
            kids.sort_unstable_by_key(|k| std::cmp::Reverse(k.size));
            kids.truncate(20);
            ViewNode {
                path: top,
                name: name.to_string(),
                size: d.size,
                items: 0,
                rec: d.rec,
                is_dir: d.is_dir,
                kind: d.kind,
                other: false,
                children: kids,
            }
        })
        .collect();
    tops.sort_unstable_by_key(|t| std::cmp::Reverse(t.size));
    tops.truncate(40);
    ViewNode {
        path: root.to_path_buf(),
        name: root.display().to_string(),
        size: tops.iter().map(|t| t.size).sum(),
        items: 0,
        rec: tops.iter().map(|t| t.rec).sum(),
        is_dir: true,
        kind: 0,
        other: false,
        children: tops,
    }
}

fn start_watch(e: &Arc<Engine>, root: &Path) {
    let w = Watch::start(root, index::cache_dir()).ok();
    e.event(Event::Watching(w.is_some()));
    *e.watch.lock() = w;
}

/// Re-read what changed under the open root, then swap the tree in. When a
/// removal interrupts it, the changes are queued and read after the removal.
fn refresh(e: &Arc<Engine>, generation: u64, changes: Changes) {
    if e.refreshing.swap(true, Relaxed) {
        return e.queue(changes);
    }
    *e.last_refresh.lock() = Instant::now();
    e.event(Event::Refreshing(true));
    let progress = Arc::new(Progress::default());
    *e.refresh_progress.lock() = progress.clone();
    // A removal that starts after this check cancels `progress` itself.
    if e.job.lock().is_some() {
        progress.cancel.store(true, Relaxed);
    }
    let fresh = {
        let guard = e.tree.read();
        guard.as_ref().filter(|_| !progress.cancel.load(Relaxed)).map(|old| scan::refresh(old, &changes, &progress))
    };
    let mut swapped = false;
    if let Some(fresh) = fresh {
        let (size, items) = (fresh.nodes[0].size, fresh.nodes[0].items);
        {
            // Checked under the lock: a removal edits the tree only after it
            // has cancelled us, so a stale tree never brings items back.
            let mut tree = e.tree.write();
            if e.generation.load(Relaxed) == generation && !progress.cancel.load(Relaxed) {
                *tree = Some(fresh);
                swapped = true;
            }
        }
        if swapped {
            e.event(Event::TreeChanged { updated: SystemTime::now(), size, items });
            e.save_index();
        }
    }
    if !swapped && progress.cancel.load(Relaxed) && e.generation.load(Relaxed) == generation {
        e.queue(changes);
    }
    e.refreshing.store(false, Relaxed);
    e.event(Event::Refreshing(false));
}

fn watcher_loop(e: &Arc<Engine>) {
    loop {
        std::thread::sleep(Duration::from_secs(1));
        if e.scanning.load(Relaxed) || e.refreshing.load(Relaxed) || e.job.lock().is_some() {
            continue;
        }
        // Queued changes (after a removal) do not wait for a quiet moment.
        let queued = e.queued.lock().take();
        if queued.is_none() && e.last_refresh.lock().elapsed() < MIN_REFRESH_GAP {
            continue;
        }
        let quiet = if queued.is_some() { Duration::ZERO } else { SETTLE };
        let seen = e.watch.lock().as_ref().and_then(|w| w.take_settled(quiet));
        if queued.is_none() && seen.is_none() {
            continue;
        }
        let mut changes = queued.unwrap_or_default();
        changes.dirty.extend(seen.unwrap_or_default());
        refresh(e, e.generation.load(Relaxed), changes);
    }
}

// ---------- removal ----------

fn empty_trash(e: &Arc<Engine>) -> Reply {
    if e.job.lock().is_some() {
        return Reply::Error("a removal is already running".into());
    }
    match crate::trashcan::entries() {
        Some(paths) => {
            let items: Vec<Item> = paths
                .iter()
                .enumerate()
                .map(|(i, p)| {
                    let meta = std::fs::symlink_metadata(p).ok();
                    let size = if meta.as_ref().is_some_and(|m| m.is_dir()) {
                        scan::scan(p, &Progress::default()).nodes[0].size
                    } else {
                        meta.map(|m| m.len()).unwrap_or(0)
                    };
                    Item { id: i as u32, path: p.clone(), size, is_dir: true }
                })
                .collect();
            run_job(e, items, paths, RemoveMode::Delete, true);
            Reply::Ok
        }
        None => {
            let freed = crate::trashcan::usage().map(|u| u.0).unwrap_or(0);
            let result = crate::trashcan::empty_via_system();
            e.event(Event::JobDone {
                mode: RemoveMode::Delete,
                trash: true,
                removed: usize::from(result.is_ok()),
                freed: if result.is_ok() { freed } else { 0 },
                failed: result.err().into_iter().collect(),
                stopped: false,
            });
            e.queue(Changes { dirty: crate::trashcan::dir().into_iter().collect(), ..Default::default() });
            Reply::Ok
        }
    }
}

fn remove_paths(e: &Arc<Engine>, paths: Vec<PathBuf>, mode: RemoveMode) -> Reply {
    if e.job.lock().is_some() {
        return Reply::Error("a removal is already running".into());
    }
    let items: Vec<Item> = {
        let guard = e.tree.read();
        let Some(t) = guard.as_ref() else { return Reply::Missing };
        paths
            .iter()
            .enumerate()
            .filter_map(|(i, p)| {
                let id = model::find(t, p).filter(|&id| id != 0 && model::exists(t, id) && !t.nodes[id as usize].group)?;
                let n = &t.nodes[id as usize];
                Some(Item { id: i as u32, path: p.clone(), size: n.size, is_dir: n.is_dir })
            })
            .collect()
    };
    if items.is_empty() {
        return Reply::Missing;
    }
    run_job(e, items, paths, mode, false);
    Reply::Ok
}

/// Run a removal on a background thread, streaming progress events and
/// dropping items from the tree as they go, then read again what it touched.
fn run_job(e: &Arc<Engine>, items: Vec<Item>, paths_by_index: Vec<PathBuf>, mode: RemoveMode, trash: bool) {
    let m = if mode == RemoveMode::Trash { Mode::Trash } else { Mode::Delete };
    let job = remove::start(items, m);
    *e.job.lock() = Some(job.clone());
    // A running refresh holds the old tree: stop it, it runs again later.
    e.refresh_progress.lock().cancel.store(true, Relaxed);
    let e = e.clone();
    std::thread::spawn(move || {
        let mut dropped = 0;
        let mut last = Instant::now();
        loop {
            let finished = job.finished.load(Relaxed);
            e.event(Event::Job(JobProgress {
                mode,
                trash,
                total_items: job.total_items,
                total_bytes: job.total_bytes,
                done_items: job.done_items.load(Relaxed),
                freed: job.freed.load(Relaxed),
                current: job.current.lock().clone(),
                stopping: job.cancel.load(Relaxed),
            }));
            if finished || last.elapsed() >= TREE_EVERY {
                drop_removed(&e, &job, &paths_by_index, &mut dropped);
                last = Instant::now();
            }
            if finished {
                break;
            }
            std::thread::sleep(PROGRESS_EVERY);
        }
        let removed: HashSet<u32> = job.removed.lock().iter().copied().collect();
        // Trashed items now sit in the trash folder, which may be under the
        // open root, and a failed delete may have emptied part of a folder.
        e.queue(Changes {
            dirty: paths_by_index.iter().filter_map(|p| p.parent()).map(Path::to_path_buf).chain(crate::trashcan::dir()).collect(),
            rescan: paths_by_index.iter().enumerate().filter(|(i, _)| !removed.contains(&(*i as u32))).map(|(_, p)| p.clone()).collect(),
            check_mtimes: false,
        });
        *e.job.lock() = None;
        e.event(Event::JobDone {
            mode,
            trash,
            removed: removed.len(),
            freed: job.freed.load(Relaxed),
            failed: job.failed.lock().clone(),
            stopped: job.cancel.load(Relaxed),
        });
        e.save_index();
    });
}

/// Drop what the job removed since the last call (`dropped` counts it) from
/// the tree and tell the UI.
fn drop_removed(e: &Engine, job: &remove::Job, paths: &[PathBuf], dropped: &mut usize) {
    let new: Vec<u32> = job.removed.lock()[*dropped..].to_vec();
    if new.is_empty() {
        return;
    }
    *dropped += new.len();
    let (size, items) = {
        let mut guard = e.tree.write();
        let Some(t) = guard.as_mut() else { return };
        for i in new {
            if let Some(id) = model::find(t, &paths[i as usize]) {
                t.remove(id);
            }
        }
        (t.nodes[0].size, t.nodes[0].items)
    };
    e.event(Event::TreeChanged { updated: SystemTime::now(), size, items });
}

// ---------- low-space report ----------

fn report(e: &Arc<Engine>, root: &Path) -> Reply {
    let from_open = {
        let guard = e.tree.read();
        guard.as_ref().filter(|t| t.root_path == root).map(|t| model::reclaimable(t, 0, usize::MAX))
    };
    let all = match from_open {
        Some(v) => v,
        None => match index::load(root) {
            Some((t, _)) => model::reclaimable(&t, 0, usize::MAX),
            None => {
                let t = scan::scan(root, &Progress::default());
                let _ = index::save(&t);
                model::reclaimable(&t, 0, usize::MAX)
            }
        },
    };
    Reply::Report {
        total: all.iter().map(|x| x.size).sum(),
        top: all.into_iter().take(3).map(|x| (x.path, x.size)).collect(),
    }
}
