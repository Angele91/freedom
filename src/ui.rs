//! The Freedom window. All work (scanning, the index, queries, removal)
//! happens in the engine process; this side only sends requests, applies
//! replies and events as they arrive, and never waits. Each part of the
//! screen tracks its own loading state and shows it in place.

use crate::client::{Client, Incoming};
use crate::theme::{self, dim, ground, inert, ink, rule};
use freedom::treemap::{Rect, squarify};
use freedom::index::{self, Saved};
use freedom::model::{self, Entry, NodeInfo, ViewNode, Volume, bytes, count};
use freedom::proto::{Event, JobProgress, RemoveMode, Reply, Request, ScanProgress, Summary};
use gpui::{
    Anchor, AnyElement, App, Bounds, ClickEvent, Context, Div, FocusHandle, FontWeight, MouseButton, MouseDownEvent,
    MouseMoveEvent, PathBuilder, PathPromptOptions, Pixels, Point, Rgba, SharedString, Stateful, TextRun, Window,
    UniformListScrollHandle, actions, anchored, canvas, deferred, div, fill, font, point, prelude::*, px, size, uniform_list,
};
use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

actions!(freedom, [Back, Quit, NavBack, NavForward, TrashSelected, DeleteSelected]);

/// Animation tick for loading indicators.
const FRAME: Duration = Duration::from_millis(100);

#[derive(Clone, Copy, PartialEq)]
enum Phase {
    Start,
    Scanning,
    Ready,
}

#[derive(Clone, Copy, PartialEq)]
enum Tab {
    Reclaim,
    Files,
}

#[derive(Clone)]
struct Confirm {
    paths: Vec<PathBuf>,
    size: u64,
    from_list: bool,
}

/// What each part of the screen is waiting for.
#[derive(Default)]
struct Loading {
    boot: bool,
    view: bool,
    lists: bool,
    info: bool,
    trash: bool,
}

impl Loading {
    fn any(&self) -> bool {
        self.boot || self.view || self.lists || self.info || self.trash
    }
}

pub struct FreedomApp {
    engine: Arc<Client>,
    focus: FocusHandle,
    phase: Phase,
    loading: Loading,
    spin: Instant,

    home: Option<PathBuf>,
    volumes: Vec<Volume>,
    indexes: Vec<Saved>,
    full_disk_access: bool,
    trash: Option<(u64, u64)>,
    trash_confirm: bool,
    /// A target the engine is opening (index load or scan start).
    opening: Option<PathBuf>,
    start_error: Option<String>,

    scan_path: PathBuf,
    snap: ScanProgress,

    summary: Option<Summary>,
    volume: Option<Volume>,
    refreshing: bool,
    watching: bool,
    updated: Option<SystemTime>,

    cur: PathBuf,
    view: Option<ViewNode>,
    here: Option<NodeInfo>,
    /// Selection by path (instant); `selected` is its info once it arrives.
    sel: Option<PathBuf>,
    selected: Option<NodeInfo>,
    hover: Option<ViewNode>,
    tab: Tab,
    rec: Vec<Entry>,
    files: Vec<Entry>,
    checked: BTreeSet<PathBuf>,
    confirm: Option<Confirm>,
    job: Option<JobProgress>,
    notice: Option<String>,

    map_hits: Rc<RefCell<Vec<Tile>>>,
    hovered: Option<SharedString>,
    /// List grouped by folder (mirrors the map) or flat.
    grouped: bool,
    collapsed: HashSet<PathBuf>,
    /// Row or folder hovered in the list, mirrored on the map.
    list_hover: Option<PathBuf>,
    nav_back: Vec<PathBuf>,
    nav_fwd: Vec<PathBuf>,
    menu: Option<(Point<Pixels>, PathBuf)>,
    /// The side list's rows, rebuilt each render; only visible ones are drawn.
    flat: Rc<Vec<FlatRow>>,
    list_scroll: UniformListScrollHandle,
    /// Number of the newest request per part of the screen.
    latest: HashMap<&'static str, u64>,
}

impl FreedomApp {
    pub fn new(window: &mut Window, cx: &mut Context<Self>, engine: Arc<Client>) -> Self {
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        // Repaint loading indicators while anything is in flight, and poll
        // Full Disk Access until it is granted.
        cx.spawn(async move |this, cx| {
            let mut n: u64 = 0;
            loop {
                cx.background_executor().timer(FRAME).await;
                n += 1;
                let alive = this.update(cx, |this, cx| {
                    if this.loading.any() || this.opening.is_some() {
                        cx.notify();
                    }
                    if !this.full_disk_access && n % 33 == 0 {
                        this.request(Request::Access, cx, |this, r, _| {
                            if let Reply::Access(a) = r {
                                this.full_disk_access = a;
                            }
                        });
                    }
                });
                if alive.is_err() {
                    break;
                }
            }
        })
        .detach();

        let mut app = Self {
            engine,
            focus,
            phase: Phase::Start,
            loading: Loading { boot: true, trash: true, ..Default::default() },
            spin: Instant::now(),
            home: None,
            volumes: Vec::new(),
            indexes: Vec::new(),
            full_disk_access: true,
            trash: None,
            trash_confirm: false,
            opening: None,
            start_error: None,
            scan_path: PathBuf::new(),
            snap: ScanProgress::default(),
            summary: None,
            volume: None,
            refreshing: false,
            watching: false,
            updated: None,
            cur: PathBuf::new(),
            view: None,
            here: None,
            sel: None,
            selected: None,
            hover: None,
            tab: Tab::Reclaim,
            rec: Vec::new(),
            files: Vec::new(),
            checked: BTreeSet::new(),
            confirm: None,
            job: None,
            notice: None,
            map_hits: Rc::new(RefCell::new(Vec::new())),
            hovered: None,
            grouped: true,
            collapsed: HashSet::new(),
            list_hover: None,
            nav_back: Vec::new(),
            nav_fwd: Vec::new(),
            menu: None,
            flat: Rc::new(Vec::new()),
            list_scroll: UniformListScrollHandle::new(),
            latest: HashMap::new(),
        };
        app.request(Request::Hello, cx, |this, r, _| {
            this.loading.boot = false;
            if let Reply::Hello { home, volumes, indexes, access } = r {
                this.home = home;
                this.volumes = volumes;
                this.indexes = indexes;
                this.full_disk_access = access;
            }
        });
        app.load_trash(cx);
        app
    }

    /// Send a request; `f` runs on the UI thread when the reply arrives.
    fn request(&self, req: Request, cx: &mut Context<Self>, f: impl FnOnce(&mut Self, Reply, &mut Context<Self>) + 'static) {
        let rx = self.engine.call(req);
        cx.spawn(async move |this, cx| {
            let reply = rx.await.unwrap_or(Reply::Error("engine stopped".into()));
            let _ = this.update(cx, |this, cx| {
                f(this, reply, cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// Like `request`, but only the newest reply for `part` counts: the
    /// engine answers in any order, and an older one would show old data.
    fn request_latest(&mut self, part: &'static str, req: Request, cx: &mut Context<Self>, f: impl FnOnce(&mut Self, Reply, &mut Context<Self>) + 'static) {
        let n = self.latest.entry(part).or_default();
        *n += 1;
        let n = *n;
        self.request(req, cx, move |this, r, cx| {
            if this.latest.get(part) == Some(&n) {
                f(this, r, cx);
            }
        });
    }

    fn load_trash(&mut self, cx: &mut Context<Self>) {
        self.loading.trash = true;
        self.request_latest("trash", Request::Trash, cx, |this, r, _| {
            this.loading.trash = false;
            if let Reply::Trash(t) = r {
                this.trash = t;
            }
        });
    }

    fn root(&self) -> Option<&Path> {
        self.summary.as_ref().map(|s| s.root.as_path())
    }

    // ---------- engine events ----------

    pub fn on_incoming(&mut self, msg: Incoming, cx: &mut Context<Self>) {
        match msg {
            Incoming::EngineRestarted => {
                self.notice = Some("the engine restarted".into());
                let again = self.root().map(Path::to_path_buf).or_else(|| (self.phase == Phase::Scanning).then(|| self.scan_path.clone()));
                if let Some(root) = again {
                    self.job = None;
                    self.open_target(root, cx);
                }
            }
            Incoming::Event(ev) => self.on_event(ev, cx),
        }
        cx.notify();
    }

    fn on_event(&mut self, ev: Event, cx: &mut Context<Self>) {
        match ev {
            Event::ScanStarted(p) => {
                self.opening = None;
                self.phase = Phase::Scanning;
                self.scan_path = p.clone();
                self.snap = ScanProgress { root: p, ..Default::default() };
                self.summary = None;
                self.clear_view();
            }
            Event::Scan(p) => {
                if self.phase == Phase::Scanning && p.root == self.scan_path {
                    self.snap = p;
                }
            }
            Event::Ready { summary, updated, indexes } => {
                self.opening = None;
                self.indexes = indexes;
                self.updated = Some(updated);
                let root = summary.root.clone();
                let same_root = self.root() == Some(root.as_path());
                self.summary = Some(summary);
                self.phase = Phase::Ready;
                if !same_root {
                    self.nav_back.clear();
                    self.nav_fwd.clear();
                    self.clear_view();
                    self.open_node(root, cx);
                } else {
                    self.load_panel(cx);
                }
                self.load_volume(cx);
            }
            Event::Refreshing(on) => self.refreshing = on,
            Event::Watching(on) => self.watching = on,
            Event::TreeChanged { updated, size, items } => {
                self.updated = Some(updated);
                if let Some(s) = self.summary.as_mut() {
                    s.size = size;
                    s.items = items;
                    // The left pane shows the open root's size too.
                    if let Some(i) = self.indexes.iter_mut().find(|i| i.root == s.root) {
                        (i.saved_at, i.size, i.items) = (updated, size, items);
                    }
                }
                if self.phase == Phase::Ready {
                    self.load_panel(cx);
                    self.load_volume(cx);
                }
            }
            Event::Job(p) => self.job = Some(p),
            Event::JobDone { mode, trash, removed, freed, failed, stopped } => {
                self.job = None;
                let verb = match (trash, mode) {
                    (true, _) => "emptied from the trash",
                    (false, RemoveMode::Trash) => "moved to trash",
                    (false, RemoveMode::Delete) => "deleted",
                };
                let mut msg = format!("{removed} {} {verb} · {} freed", if removed == 1 { "item" } else { "items" }, bytes(freed));
                if stopped {
                    msg.push_str(" · stopped");
                }
                if let Some(f) = failed.first() {
                    msg.push_str(&format!(" · {} failed: {f}", failed.len()));
                }
                self.notice = Some(msg);
                self.load_trash(cx);
                self.load_volume(cx);
            }
            Event::Error(e) => {
                self.opening = None;
                if self.phase == Phase::Ready {
                    self.notice = Some(e);
                } else {
                    self.start_error = Some(e);
                }
            }
        }
    }

    fn load_volume(&mut self, cx: &mut Context<Self>) {
        if let Some(root) = self.root().map(Path::to_path_buf) {
            self.request_latest("volume", Request::VolumeFor(root), cx, |this, r, _| {
                if let Reply::Volume(v) = r {
                    this.volume = v;
                }
            });
        }
        self.request_latest("volumes", Request::Volumes, cx, |this, r, _| {
            if let Reply::Volumes(v) = r {
                this.volumes = v;
            }
        });
    }

    // ---------- opening a target ----------

    /// Open `path` and show what tools can rebuild (the low-space
    /// notification's "Review" lands here).
    pub fn review(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        self.set_tab(Tab::Reclaim);
        if self.phase == Phase::Ready && self.root() == Some(path.as_path()) {
            self.open_node(path, cx);
        } else {
            self.open_target(path, cx);
        }
    }

    /// Open a folder: from its saved index when there is one (refreshed in
    /// the background), otherwise with a full scan.
    pub fn open_target(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        self.open_with(path, false, cx);
    }

    fn open_with(&mut self, path: PathBuf, rescan: bool, cx: &mut Context<Self>) {
        if self.job.is_some() {
            self.notice = Some("wait for the removal to finish".into());
            cx.notify();
            return;
        }
        self.start_error = None;
        self.notice = None;
        self.menu = None;
        self.confirm = None;
        self.opening = Some(path.clone());
        self.engine.send(Request::Open { path, rescan });
        cx.notify();
    }

    fn clear_view(&mut self) {
        self.view = None;
        self.here = None;
        self.sel = None;
        self.selected = None;
        self.hover = None;
        self.rec.clear();
        self.files.clear();
        self.checked.clear();
        self.list_hover = None;
    }

    fn pick_folder(&mut self, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Scan".into()),
        });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = rx.await {
                if let Some(p) = paths.into_iter().next() {
                    this.update(cx, |this, cx| this.open_target(p, cx)).ok();
                }
            }
        })
        .detach();
    }

    // ---------- navigation ----------

    /// Show `path` in the map and lists; the old content stays on screen,
    /// dimmed, until each part's reply arrives.
    fn open_node(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        if self.sel.as_ref().is_some_and(|s| !s.starts_with(&path) || *s == path) {
            self.sel = None;
            self.selected = None;
        }
        self.cur = path;
        self.list_hover = None;
        self.hover = None;
        self.menu = None;
        self.load_panel(cx);
    }

    /// (Re)load everything shown for the current folder and selection.
    fn load_panel(&mut self, cx: &mut Context<Self>) {
        let cur = self.cur.clone();
        self.loading.view = true;
        self.loading.lists = true;
        let p = cur.clone();
        self.request_latest("view", Request::View(cur.clone()), cx, move |this, r, cx| {
            if this.cur != p {
                return;
            }
            this.loading.view = false;
            match r {
                Reply::View(v) => {
                    // The block under the pointer may be gone or smaller.
                    this.hover = this.hover.take().and_then(|h| find_block(&v, &h).cloned());
                    this.view = Some(v);
                }
                Reply::Missing => this.cur_missing(cx),
                _ => {}
            }
        });
        let p = cur.clone();
        self.request_latest("here", Request::Info(cur.clone()), cx, move |this, r, _| {
            if this.cur == p {
                if let Reply::Info(i) = r {
                    this.here = Some(i);
                }
            }
        });
        let p = cur.clone();
        self.request_latest("lists", Request::Lists(cur), cx, move |this, r, _| {
            if this.cur != p {
                return;
            }
            this.loading.lists = false;
            if let Reply::Lists { rec, files } = r {
                this.list_hover = this.list_hover.take().filter(|h| rec.iter().chain(&files).any(|e| e.path.starts_with(h)));
                this.rec = rec;
                this.files = files;
                let mut checked = std::mem::take(&mut this.checked);
                checked.retain(|c| this.entries().iter().any(|e| &e.path == c));
                this.checked = checked;
            }
        });
        if let Some(s) = self.sel.clone() {
            self.load_selected(s, cx);
        }
    }

    /// The folder on screen no longer exists: go to the closest one that does.
    fn cur_missing(&mut self, cx: &mut Context<Self>) {
        let Some(root) = self.root().map(Path::to_path_buf) else { return };
        if self.cur != root {
            let up = self.cur.parent().map(Path::to_path_buf).filter(|p| p.starts_with(&root)).unwrap_or(root);
            self.open_node(up, cx);
        }
    }

    /// Navigate the map to `path`, recording where we came from.
    fn go(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        if path == self.cur {
            return;
        }
        self.nav_back.push(self.cur.clone());
        self.nav_fwd.clear();
        self.open_node(path, cx);
    }

    fn step(&mut self, forward: bool, cx: &mut Context<Self>) {
        if self.phase != Phase::Ready {
            return;
        }
        let next = if forward { self.nav_fwd.pop() } else { self.nav_back.pop() };
        if let Some(path) = next {
            if forward {
                self.nav_back.push(self.cur.clone());
            } else {
                self.nav_fwd.push(self.cur.clone());
            }
            self.confirm = None;
            self.open_node(path, cx);
        }
        cx.notify();
    }

    fn select(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        self.confirm = None;
        if self.sel.as_ref() == Some(&path) {
            self.sel = None;
            self.selected = None;
            return;
        }
        self.sel = Some(path.clone());
        self.selected = None;
        self.load_selected(path, cx);
    }

    fn select_only(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        if self.sel.as_ref() != Some(&path) {
            self.select(path, cx);
        }
    }

    fn load_selected(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        self.loading.info = true;
        self.request_latest("selected", Request::Info(path.clone()), cx, move |this, r, _| {
            if this.sel.as_ref() != Some(&path) {
                return;
            }
            this.loading.info = false;
            match r {
                Reply::Info(i) => this.selected = Some(i),
                _ => {
                    this.sel = None;
                    this.selected = None;
                }
            }
        });
    }

    fn back(&mut self, cx: &mut Context<Self>) {
        if self.phase != Phase::Ready {
            return;
        }
        if self.menu.is_some() {
            self.menu = None;
        } else if self.confirm.is_some() {
            self.confirm = None;
        } else if self.sel.is_some() {
            self.sel = None;
            self.selected = None;
        } else if self.root().is_some_and(|r| r != self.cur) {
            if let Some(up) = self.cur.parent().map(Path::to_path_buf) {
                self.go(up, cx);
            }
        }
        cx.notify();
    }

    // ---------- removal ----------

    /// Switch lists. Checks do not carry over, so a removal never includes
    /// rows that are not on screen.
    fn set_tab(&mut self, tab: Tab) {
        if self.tab != tab {
            self.tab = tab;
            self.checked.clear();
            self.confirm = None;
        }
    }

    /// The rows of the list on screen.
    fn entries(&self) -> &Vec<Entry> {
        if self.tab == Tab::Reclaim { &self.rec } else { &self.files }
    }

    fn size_of(&self, p: &Path) -> u64 {
        self.rec
            .iter()
            .chain(&self.files)
            .find(|e| e.path == p)
            .map(|e| e.size)
            .or_else(|| self.selected.as_ref().filter(|s| s.path == p).map(|s| s.size))
            .unwrap_or(0)
    }

    fn start_removal(&mut self, paths: Vec<PathBuf>, mode: RemoveMode, cx: &mut Context<Self>) {
        let root = self.root().map(Path::to_path_buf);
        let paths: Vec<PathBuf> = paths.into_iter().filter(|p| Some(p) != root.as_ref()).collect();
        if self.job.is_some() || paths.is_empty() {
            return;
        }
        let total_bytes = paths.iter().map(|p| self.size_of(p)).sum();
        // Show the job at once; the engine's progress replaces this.
        self.job = Some(JobProgress {
            mode,
            trash: false,
            total_items: paths.len(),
            total_bytes,
            done_items: 0,
            freed: 0,
            current: String::new(),
            stopping: false,
        });
        self.confirm = None;
        self.menu = None;
        self.notice = None;
        self.request(Request::Remove { paths, mode }, cx, |this, r, _| match r {
            Reply::Ok => {}
            Reply::Error(e) => {
                this.job = None;
                this.notice = Some(e);
            }
            _ => {
                this.job = None;
                this.notice = Some("nothing to remove: it is already gone".into());
            }
        });
        cx.notify();
    }

    fn empty_trash(&mut self, cx: &mut Context<Self>) {
        if self.job.is_some() {
            return;
        }
        self.trash_confirm = false;
        let (b, n) = self.trash.unwrap_or((0, 0));
        self.job = Some(JobProgress {
            mode: RemoveMode::Delete,
            trash: true,
            total_items: n as usize,
            total_bytes: b,
            done_items: 0,
            freed: 0,
            current: String::new(),
            stopping: false,
        });
        self.request(Request::EmptyTrash, cx, |this, r, _| {
            if let Reply::Error(e) = r {
                this.job = None;
                this.notice = Some(e);
            }
        });
        cx.notify();
    }

    /// Supr / cmd-⌫: move the selection to the trash.
    fn trash_selected(&mut self, cx: &mut Context<Self>) {
        self.menu = None;
        if self.phase == Phase::Ready {
            if let Some(p) = self.sel.clone() {
                self.start_removal(vec![p], RemoveMode::Trash, cx);
            }
        }
        cx.notify();
    }

    /// ⇧Supr: ask to delete the selection permanently.
    fn delete_selected(&mut self, cx: &mut Context<Self>) {
        self.menu = None;
        if self.phase == Phase::Ready && self.job.is_none() {
            if let Some(p) = self.sel.clone().filter(|p| Some(p.as_path()) != self.root()) {
                let size = self.size_of(&p);
                self.confirm = Some(Confirm { paths: vec![p], size, from_list: false });
            }
        }
        cx.notify();
    }

    fn open_menu(&mut self, path: PathBuf, at: Point<Pixels>, cx: &mut Context<Self>) {
        if self.phase != Phase::Ready || Some(path.as_path()) == self.root() {
            return;
        }
        self.select_only(path.clone(), cx);
        self.menu = Some((at, path));
        cx.notify();
    }

    /// What the map should focus: a list row hovered wins over the
    /// selection. That item and every folder above it.
    fn focus_chain(&self) -> Vec<PathBuf> {
        self.list_hover.as_ref().or(self.sel.as_ref()).map(|p| p.ancestors().map(Path::to_path_buf).collect()).unwrap_or_default()
    }
}

/// The block of `v` that shows the same thing as `h`.
fn find_block<'a>(v: &'a ViewNode, h: &ViewNode) -> Option<&'a ViewNode> {
    if v.path == h.path && v.other == h.other { Some(v) } else { v.children.iter().find_map(|c| find_block(c, h)) }
}

// ---------- shared pieces ----------

fn text(s: impl Into<SharedString>) -> Div {
    div().child(s.into())
}

fn label(s: impl Into<SharedString>) -> Div {
    div().text_size(px(11.)).text_color(dim()).child(s.into())
}

fn hsep() -> Div {
    div().w(px(1.)).h(px(14.)).flex_none().bg(rule())
}

/// Paint vertical 1px hairlines across `b` every `pitch` px.
fn hatch(window: &mut Window, b: Bounds<Pixels>, pitch: f32, color: Rgba) {
    let w: f32 = b.size.width.into();
    let mut x = 0.0;
    while x < w {
        window.paint_quad(fill(Bounds::new(point(b.origin.x + px(x), b.origin.y), size(px(1.), b.size.height)), color));
        x += pitch;
    }
}

fn hatch_h(window: &mut Window, b: Bounds<Pixels>, pitch: f32, color: Rgba) {
    let h: f32 = b.size.height.into();
    let mut y = 0.0;
    while y < h {
        window.paint_quad(fill(Bounds::new(point(b.origin.x, b.origin.y + px(y)), size(b.size.width, px(1.))), color));
        y += pitch;
    }
}

/// The loading indicator every module uses: a short block of hairlines
/// sweeping across a 3px strip. Stateless; driven by elapsed time.
fn loader(since: Instant) -> impl IntoElement {
    let t = since.elapsed().as_millis() as f32;
    canvas(|_, _, _| {}, move |b, _, window, _| {
        let w: f32 = b.size.width.into();
        let run = 64.0_f32.min(w / 3.0);
        let x = (t * 0.35) % (w + run) - run;
        let (x0, x1) = (x.max(0.0), (x + run).min(w));
        if x1 > x0 {
            hatch(window, Bounds::new(point(b.origin.x + px(x0), b.origin.y), size(px(x1 - x0), b.size.height)), 2.0, ink());
        }
    })
    .w_full()
    .h(px(3.))
    .flex_none()
}

// ---------- render ----------

impl Render for FreedomApp {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t0 = Instant::now();
        let el = self.render_root(cx);
        log::debug!(target: "freedom::perf", "render {:.2} ms", t0.elapsed().as_secs_f64() * 1000.0);
        el
    }
}

impl FreedomApp {
    fn render_root(&mut self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        // One layout for everything: disks on the left, the map in the
        // middle (live while scanning, interactive once done), lists right.
        let right: Option<AnyElement> = match self.phase {
            Phase::Start => None,
            Phase::Scanning => Some(self.render_finds().into_any_element()),
            Phase::Ready => Some(self.render_side(cx).into_any_element()),
        };
        div()
            .id("root")
            .track_focus(&self.focus)
            .on_action(cx.listener(|this, _: &Back, _, cx| this.back(cx)))
            .on_action(cx.listener(|this, _: &NavBack, _, cx| this.step(false, cx)))
            .on_action(cx.listener(|this, _: &NavForward, _, cx| this.step(true, cx)))
            .on_action(cx.listener(|this, _: &TrashSelected, _, cx| this.trash_selected(cx)))
            .on_action(cx.listener(|this, _: &DeleteSelected, _, cx| this.delete_selected(cx)))
            .size_full()
            .flex()
            .flex_col()
            .bg(ground())
            .text_color(ink())
            .font_family(theme::FONT)
            .text_size(px(12.))
            .line_height(px(18.))
            .child(self.render_status(cx))
            .child(div().flex_1().min_h_0().flex().child(self.render_targets(cx)).child(self.render_center(cx)).children(right))
            .children(self.render_menu(cx))
    }
}

impl FreedomApp {
    /// A text button. Primary is solid white; ghost is outlined. Hover
    /// inverts it; the hovered button is tracked here so its label is
    /// recoloured explicitly. Disabled is a black ground with a rule border
    /// and dim text, never a grey slab.
    fn btn(&self, id: impl Into<SharedString>, title: impl Into<SharedString>, primary: bool, enabled: bool, cx: &mut Context<Self>) -> Stateful<Div> {
        let id: SharedString = id.into();
        let base = div().id(id.clone()).flex().items_center().justify_center().px_3().py_1().border_1().whitespace_nowrap();
        if !enabled {
            return base.border_color(rule()).bg(ground()).text_color(dim()).child(title.into());
        }
        let hovered = self.hovered.as_ref() == Some(&id);
        let (fg, bg) = if primary != hovered { (ground(), ink()) } else { (ink(), ground()) };
        base.border_color(ink()).cursor_pointer().bg(bg).text_color(fg).child(title.into()).on_hover(self.hover_listener(id, cx))
    }

    fn hover_listener(&self, id: SharedString, cx: &mut Context<Self>) -> impl Fn(&bool, &mut Window, &mut App) + 'static {
        cx.listener(move |this, on: &bool, _, cx| {
            if *on {
                this.hovered = Some(id.clone());
            } else if this.hovered.as_ref() == Some(&id) {
                this.hovered = None;
            }
            cx.notify();
        })
    }

    /// A small square history button for the path bar.
    fn nav_btn(&self, id: &'static str, glyph: &'static str, enabled: bool, cx: &mut Context<Self>) -> Stateful<Div> {
        let base = div().id(id).w(px(22.)).h(px(20.)).flex().items_center().justify_center().border_1().flex_none().child(glyph);
        if !enabled {
            return base.border_color(rule()).text_color(dim());
        }
        let lit = self.hovered.as_deref() == Some(id);
        base.border_color(ink()).cursor_pointer().when(lit, |d| d.bg(ink()).text_color(ground())).on_hover(self.hover_listener(id.into(), cx))
    }

    /// The root currently open, being opened or being scanned.
    fn active_root(&self) -> Option<PathBuf> {
        self.opening.clone().or_else(|| match self.phase {
            Phase::Start => None,
            Phase::Scanning => Some(self.scan_path.clone()),
            Phase::Ready => self.root().map(Path::to_path_buf),
        })
    }

    // ---------- left: disks, folders, trash ----------

    fn render_targets(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let saved_meta = |root: &Path| {
            self.indexes.iter().find(|s| s.root == root).map(|s| format!("indexed {} · {}", index::ago(s.saved_at), bytes(s.size)))
        };
        let active = self.active_root();
        let mut list = div().id("targets").flex_1().min_h_0().overflow_y_scroll().flex().flex_col();
        let mut shown: Vec<PathBuf> = Vec::new();

        if self.loading.boot {
            list = list.child(div().px(px(14.)).py(px(10.)).flex().flex_col().gap_2().text_color(dim()).child("loading disks…").child(loader(self.spin)));
        }
        if let Some(home) = self.home.clone() {
            let meta = saved_meta(&home).unwrap_or_else(|| "not scanned yet".into());
            shown.push(home.clone());
            let opening = self.opening.as_ref() == Some(&home);
            let row = self.target_row("t-home", "home", home.display().to_string(), meta, None, active.as_ref() == Some(&home), opening, cx);
            list = list.child(row.on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.open_target(home.clone(), cx))));
        }
        for (i, v) in self.volumes.clone().into_iter().enumerate() {
            let mount = PathBuf::from(&v.mount);
            let meta = format!("{} free of {}", bytes(v.available), bytes(v.total));
            let frac = if v.total > 0 { v.used() as f32 / v.total as f32 } else { 0.0 };
            let name = if v.name.is_empty() { v.mount.clone() } else { v.name.to_lowercase() };
            shown.push(mount.clone());
            let opening = self.opening.as_ref() == Some(&mount);
            let row = self.target_row(format!("t-vol-{i}"), name, v.mount.clone(), meta, Some(frac), active.as_ref() == Some(&mount), opening, cx);
            list = list.child(row.on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.open_target(mount.clone(), cx))));
        }
        // Folders scanned before, opened instantly from their saved index.
        let saved: Vec<Saved> = self.indexes.iter().filter(|s| !shown.contains(&s.root)).take(6).cloned().collect();
        if !saved.is_empty() {
            list = list.child(label("folders").px(px(14.)).pt(px(16.)).pb(px(4.)));
        }
        for (i, s) in saved.into_iter().enumerate() {
            let name = s.root.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| s.root.display().to_string());
            let meta = format!("indexed {} · {}", index::ago(s.saved_at), bytes(s.size));
            let root = s.root.clone();
            let opening = self.opening.as_ref() == Some(&root);
            let row = self.target_row(format!("t-saved-{i}"), name, s.root.display().to_string(), meta, None, active.as_ref() == Some(&root), opening, cx);
            list = list.child(row.on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.open_target(root.clone(), cx))));
        }
        list = list.child(
            self.target_row("t-pick", "choose a folder…", String::new(), String::new(), None, false, false, cx)
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.pick_folder(cx))),
        );

        // Ask once for Full Disk Access instead of folder-by-folder prompts.
        let access = (!self.full_disk_access).then(|| {
            div()
                .flex_none()
                .mx(px(12.))
                .mb(px(12.))
                .p(px(12.))
                .border_1()
                .border_color(ink())
                .flex()
                .flex_col()
                .gap_2()
                .child(div().font_weight(FontWeight::SEMIBOLD).child("full disk access is off"))
                .child(div().text_color(dim()).child("macOS asks folder by folder and hides other apps' data. grant it once; macOS keeps it."))
                .child(self.btn("fda-open", "open system settings", true, true, cx).on_click(cx.listener(|_, _: &ClickEvent, _, cx| {
                    cx.open_url(freedom::access::SETTINGS_URL);
                })))
        });

        div()
            .w(px(260.))
            .flex_none()
            .h_full()
            .flex()
            .flex_col()
            .border_r_1()
            .border_color(ink())
            .child(label("disks").px(px(14.)).pt(px(12.)).pb(px(4.)))
            .child(list)
            .child(self.render_trash(cx))
            .children(access)
    }

    /// The system trash: its size and a button to empty it.
    fn render_trash(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let mut box_ = div().flex_none().border_t_1().border_color(ink()).p(px(12.)).flex().flex_col().gap_2();
        let trash_job = self.job.clone().filter(|j| j.trash);
        let head = div().flex().items_center().gap_2().child(icon_el(Icon::Trash, ink())).child(div().font_weight(FontWeight::SEMIBOLD).child("trash"));
        if let Some(j) = trash_job {
            let frac = if j.total_bytes > 0 { j.freed as f32 / j.total_bytes as f32 } else { 0.0 };
            return box_
                .child(head.child(div().ml_auto().text_color(dim()).child(format!("{} of {}", bytes(j.freed.min(j.total_bytes)), bytes(j.total_bytes)))))
                .child(progress_cells(frac))
                .child(div().text_color(dim()).child("emptying…"));
        }
        let size_line = match (self.loading.trash, self.trash) {
            (true, None) => "measuring…".to_string(),
            (_, Some((0, _))) => "empty".to_string(),
            (_, Some((b, n))) => format!("{} · {} files", bytes(b), count(n)),
            (false, None) => "needs full disk access".to_string(),
        };
        box_ = box_.child(head.child(div().ml_auto().text_color(dim()).child(size_line)));
        if self.loading.trash {
            box_ = box_.child(loader(self.spin));
        }
        let has_any = !matches!(self.trash, Some((0, _)));
        if self.trash_confirm {
            return box_
                .child(div().child("empty the trash permanently? this cannot be undone."))
                .child(
                    div()
                        .flex()
                        .gap_2()
                        .child(self.btn("trash-yes", "empty trash", true, true, cx).on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.empty_trash(cx))))
                        .child(self.btn("trash-no", "cancel", false, true, cx).on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                            this.trash_confirm = false;
                            cx.notify();
                        }))),
                );
        }
        box_.child(self.btn("trash-empty", "empty trash…", false, has_any && self.job.is_none(), cx).w_full().on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
            this.trash_confirm = true;
            cx.notify();
        })))
    }

    #[allow(clippy::too_many_arguments)]
    fn target_row(
        &self,
        id: impl Into<SharedString>,
        name: impl Into<SharedString>,
        path: String,
        meta: String,
        usage: Option<f32>,
        active: bool,
        opening: bool,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let id: SharedString = id.into();
        let lit = active || self.hovered.as_ref() == Some(&id);
        let (fg, bg) = if lit { (ground(), ink()) } else { (ink(), ground()) };
        let mut row = div()
            .id(id.clone())
            .flex()
            .flex_col()
            .px(px(14.))
            .py(px(10.))
            .border_b_1()
            .border_color(rule())
            .cursor_pointer()
            .bg(bg)
            .text_color(fg)
            .on_hover(self.hover_listener(id, cx))
            .child(div().font_weight(FontWeight::MEDIUM).truncate().child(name.into()));
        if !path.is_empty() {
            row = row.child(div().opacity(0.62).truncate().child(path));
        }
        if opening {
            row = row.child(div().opacity(0.62).text_size(px(11.)).child("opening…"));
        } else if !meta.is_empty() {
            row = row.child(div().opacity(0.62).text_size(px(11.)).truncate().child(meta));
        }
        if let Some(frac) = usage {
            let color = fg;
            row = row.child(
                div().mt(px(6.)).h(px(7.)).w_full().border_b_1().border_r_1().border_color(color).child(
                    canvas(|_, _, _| {}, move |b, _, window, _| {
                        let used = Bounds::new(b.origin, size(b.size.width * frac, b.size.height));
                        hatch(window, used, 3.0, color);
                    })
                    .size_full(),
                ),
            );
        }
        if opening {
            row = row.child(div().mt(px(6.)).child(loader(self.spin)));
        }
        row
    }

    // ---------- middle: the map ----------

    fn render_center(&mut self, cx: &mut Context<Self>) -> AnyElement {
        match self.phase {
            Phase::Ready => self.render_mapcol(cx).into_any_element(),
            Phase::Scanning => self.render_live_map().into_any_element(),
            Phase::Start => div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .justify_center()
                .px(px(56.))
                .child(div().text_size(px(72.)).line_height(px(76.)).font_weight(FontWeight::EXTRA_LIGHT).child("freedom"))
                .child(
                    div()
                        .mt(px(20.))
                        .text_size(px(14.))
                        .line_height(px(21.))
                        .text_color(dim())
                        .child("find what fills the disk.")
                        .child("reclaim what your tools can rebuild.")
                        .child(div().mt(px(20.)).child(match &self.opening {
                            Some(p) => format!("opening {}…", p.display()),
                            None => "pick a disk or folder on the left.".to_string(),
                        })),
                )
                .children(self.opening.as_ref().map(|_| div().mt(px(12.)).w(px(320.)).child(loader(self.spin))))
                .children(self.start_error.clone().map(|e| div().mt(px(16.)).child(e)))
                .into_any_element(),
        }
    }

    /// The same treemap as the results, growing as folders are read.
    fn render_live_map(&self) -> impl IntoElement {
        let s = &self.snap;
        let live = s.live.clone().filter(|v| !v.children.is_empty());
        let empty = live.is_none();
        let grid = canvas(move |b, _, _| live.as_ref().map(|v| layout_map(v, b)).unwrap_or_default(), |_, tiles, window, cx| paint_map(&tiles, &[], window, cx)).size_full();
        div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .child(
                div()
                    .h(px(32.))
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap_2()
                    .px(px(16.))
                    .border_b_1()
                    .border_color(rule())
                    .whitespace_nowrap()
                    .overflow_hidden()
                    .child(div().flex_none().child(self.scan_path.display().to_string()))
                    .child(div().flex_none().text_color(dim()).child("·"))
                    .child(div().flex_1().min_w_0().text_color(dim()).overflow_hidden().text_ellipsis_start().child(s.current.clone())),
            )
            .child(loader(self.spin))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .m(px(14.))
                    .relative()
                    .child(grid)
                    .when(empty, |d| d.child(div().absolute().top(px(0.)).left(px(0.)).text_color(dim()).child("reading the first folders…"))),
            )
            .child(
                div()
                    .min_h(px(64.))
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(20.))
                    .px(px(16.))
                    .border_t_1()
                    .border_color(ink())
                    .text_color(dim())
                    .child(swatch_row(false, "denser bars = larger"))
                    .child(swatch_row(true, "solid white = rebuilt by a tool")),
            )
    }

    // ---------- right while scanning ----------

    fn render_finds(&self) -> impl IntoElement {
        let s = &self.snap;
        let root = s.root.clone();
        let finds = s.finds.iter().map(|f| {
            let rel = Path::new(&f.path).strip_prefix(&root).map(|p| p.display().to_string()).unwrap_or_else(|_| f.path.clone());
            let row = div()
                .flex()
                .flex_col()
                .px(px(12.))
                .py(px(6.))
                .border_b_1()
                .border_color(rgba_rule_soft())
                .child(
                    div()
                        .flex()
                        .gap_2()
                        .child(div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis_start().child(rel))
                        .child(div().flex_none().child(bytes(f.size))),
                );
            if f.kind > 0 {
                row.bg(ink()).text_color(ground()).child(div().text_size(px(11.)).opacity(0.7).child(model::kind_label(f.kind)))
            } else {
                row
            }
        });
        div()
            .w(px(360.))
            .flex_none()
            .h_full()
            .flex()
            .flex_col()
            .border_l_1()
            .border_color(ink())
            .child(div().h(px(32.)).flex_none().flex().items_center().px(px(12.)).border_b_1().border_color(rule()).text_color(dim()).child("largest so far"))
            .when(s.finds.is_empty(), |d| d.child(div().p(px(12.)).flex().flex_col().gap_2().text_color(dim()).child("waiting for the first folders…").child(loader(self.spin))))
            .child(div().flex_1().min_h_0().overflow_hidden().children(finds))
            .child(
                div()
                    .flex_none()
                    .flex()
                    .justify_between()
                    .p(px(12.))
                    .border_t_1()
                    .border_color(ink())
                    .text_color(dim())
                    .child("rebuildable so far")
                    .child(div().text_color(ink()).font_weight(FontWeight::SEMIBOLD).child(bytes(s.rec))),
            )
    }

    // ---------- top bar ----------

    fn render_status(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let mut bar = div()
            .h(px(36.))
            .flex_none()
            .flex()
            .items_center()
            .gap(px(12.))
            .pl(px(16.))
            .pr(px(12.))
            .border_b_1()
            .border_color(ink())
            .whitespace_nowrap()
            .overflow_hidden()
            .child(div().w(px(232.)).flex_none().font_weight(FontWeight::SEMIBOLD).child("freedom"));

        if self.phase == Phase::Scanning {
            let s = &self.snap;
            let stat = |k: &str, v: String| div().flex().gap_1().child(div().text_color(dim()).child(k.to_string())).child(v);
            return bar
                .child(stat("files", count(s.files)))
                .child(hsep())
                .child(stat("folders", count(s.dirs)))
                .child(hsep())
                .child(stat("size", bytes(s.bytes)))
                .child(hsep())
                .child(stat("unreadable", count(s.errors)))
                .child(hsep())
                .child(stat("elapsed", format!("{:.1} s", s.elapsed_ms as f32 / 1000.0)))
                .child(div().flex_1())
                .child(self.btn("stop-scan", "stop and show results", false, true, cx).on_click(cx.listener(|this, _: &ClickEvent, _, _| this.engine.send(Request::CancelScan))));
        }

        let Some(s) = self.summary.clone().filter(|_| self.phase == Phase::Ready) else { return bar };
        let busy = self.job.is_some();
        if let Some(v) = &self.volume {
            bar = bar.child(div().flex().gap_1().child(div().font_weight(FontWeight::SEMIBOLD).child(bytes(v.available))).child(format!("free of {}", bytes(v.total))));
        }
        bar = bar.child(hsep()).child(format!("{} files", count(s.items)));
        if !s.from_index {
            bar = bar.child(hsep()).child(format!("{:.1} s", s.elapsed_ms as f32 / 1000.0));
        }
        if s.errors > 0 {
            bar = bar.child(hsep()).child(div().text_color(dim()).child(format!("{} unreadable", count(s.errors))));
        }
        if s.cancelled {
            bar = bar.child(hsep()).child(div().text_color(dim()).child("partial scan"));
        }
        let index_state = if self.refreshing {
            Some("updating index…".to_string())
        } else {
            self.updated.map(|t| format!("{}updated {}", if self.watching { "watching · " } else { "" }, index::ago(t)))
        };
        if let Some(st) = index_state {
            bar = bar.child(hsep()).child(div().text_color(dim()).child(st));
        }
        let root = s.root;
        bar.child(div().flex_1()).child(self.btn("rescan", "rescan", true, !busy, cx).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.open_with(root.clone(), true, cx))))
    }

    fn render_mapcol(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let mut crumbs = div()
            .h(px(32.))
            .flex_none()
            .flex()
            .items_center()
            .gap_1()
            .px(px(16.))
            .border_b_1()
            .border_color(rule())
            .whitespace_nowrap()
            .overflow_hidden();
        let (can_back, can_fwd) = (!self.nav_back.is_empty(), !self.nav_fwd.is_empty());
        crumbs = crumbs
            .child(self.nav_btn("nav-back", "←", can_back, cx).on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.step(false, cx))))
            .child(self.nav_btn("nav-fwd", "→", can_fwd, cx).on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.step(true, cx))))
            .child(div().w(px(8.)));
        // The path bar works from the path alone, before any reply arrives.
        let root = self.root().map(Path::to_path_buf).unwrap_or_default();
        let mut parts: Vec<PathBuf> = self.cur.ancestors().take_while(|p| p.starts_with(&root)).map(Path::to_path_buf).collect();
        parts.reverse();
        for (i, p) in parts.into_iter().enumerate() {
            if i > 0 {
                crumbs = crumbs.child(div().text_color(dim()).child("/"));
            }
            let name = if i == 0 { p.display().to_string() } else { p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default() };
            let is_here = p == self.cur;
            let target = p.clone();
            crumbs = crumbs.child(
                div()
                    .id(SharedString::from(format!("crumb-{}", p.display())))
                    .cursor_pointer()
                    .text_color(if is_here { ink() } else { dim() })
                    .hover(|s| s.text_color(ink()))
                    .child(name)
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.go(target.clone(), cx);
                        cx.notify();
                    })),
            );
        }
        crumbs = crumbs.child(div().flex_1());
        if let Some(here) = self.here.as_ref().filter(|h| h.path == self.cur) {
            crumbs = crumbs.child(div().text_color(dim()).child(format!("{} · {} files", bytes(here.size), count(here.items))));
        }

        div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .child(crumbs)
            .child(if self.loading.view { loader(self.spin).into_any_element() } else { div().h(px(3.)).flex_none().into_any_element() })
            .child(div().flex_1().min_h_0().mx(px(14.)).mb(px(14.)).mt(px(11.)).child(self.render_map(cx)))
            .child(self.render_detail(cx))
    }

    fn render_map(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(view) = self.view.clone() else {
            return div().id("map").size_full().text_color(dim()).child("loading map…");
        };
        // A view of another folder is stale: keep it visible, dimmed.
        let stale = view.path != self.cur;
        if view.children.is_empty() && !stale {
            return div().id("map").child(div().text_color(dim()).child("this folder is empty."));
        }
        let hits = self.map_hits.clone();
        let chain = if stale { Vec::new() } else { self.focus_chain() };
        let map = canvas(
            move |b, _, _| {
                let tiles = layout_map(&view, b);
                *hits.borrow_mut() = tiles.clone();
                tiles
            },
            move |_, tiles, window, cx| paint_map(&tiles, &chain, window, cx),
        )
        .size_full();

        div()
            .id("map")
            .size_full()
            .cursor_pointer()
            .when(stale, |d| d.opacity(0.4))
            .child(map)
            .on_click(cx.listener(|this, e: &ClickEvent, _, cx| {
                let Some(hit) = this.hit(e.position()) else { return };
                if hit.node.other {
                    return;
                }
                if e.click_count() >= 2 && hit.node.is_dir {
                    this.go(hit.node.path, cx);
                } else {
                    this.select(hit.node.path, cx);
                }
                cx.notify();
            }))
            .on_mouse_down(MouseButton::Right, cx.listener(|this, e: &MouseDownEvent, _, cx| {
                if let Some(hit) = this.hit(e.position).filter(|h| !h.node.other) {
                    this.open_menu(hit.node.path, e.position, cx);
                }
            }))
            .on_mouse_move(cx.listener(|this, e: &MouseMoveEvent, _, cx| {
                let next = this.hit(e.position).filter(|h| !h.node.other).map(|h| h.node);
                if next.as_ref().map(|n| &n.path) != this.hover.as_ref().map(|n| &n.path) {
                    this.hover = next;
                    cx.notify();
                }
            }))
            .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                if !*hovered && this.hover.is_some() {
                    this.hover = None;
                    cx.notify();
                }
            }))
    }

    /// The innermost tile under `p`.
    fn hit(&self, p: Point<Pixels>) -> Option<Tile> {
        if self.view.as_ref().is_some_and(|v| v.path != self.cur) {
            return None;
        }
        self.map_hits.borrow().iter().rev().find(|t| t.b.contains(&p)).cloned()
    }

    fn render_detail(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let busy = self.job.is_some();
        let bar = div().min_h(px(64.)).flex_none().flex().items_center().gap_4().px(px(16.)).py(px(10.)).border_t_1().border_color(ink());
        if let Some(path) = self.sel.clone() {
            let info = self.selected.clone().filter(|s| s.path == path);
            let name = path.display().to_string();
            let mut main = div().flex_1().min_w_0().flex().flex_col().child(div().overflow_hidden().whitespace_nowrap().text_ellipsis_start().child(name));
            main = match &info {
                Some(s) => main.child(
                    div()
                        .flex()
                        .gap_2()
                        .items_center()
                        .min_w_0()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_color(dim())
                        .child(div().flex_none().text_color(ink()).font_weight(FontWeight::SEMIBOLD).child(bytes(s.size)))
                        .when(s.is_dir, |d| d.child(format!("· {} files", count(s.items))))
                        .when(s.kind > 0, |d| {
                            d.child(div().bg(ink()).text_color(ground()).px_1().child(model::kind_label(s.kind))).child(format!("rebuilt by {}", model::kind_regen(s.kind)))
                        }),
                ),
                None => main.child(div().pt(px(6.)).w(px(160.)).child(loader(self.spin))),
            };
            let is_dir = info.as_ref().map(|s| s.is_dir).unwrap_or(false);
            let size_ = info.as_ref().map(|s| s.size).unwrap_or(0);
            let confirming = self.confirm.as_ref().is_some_and(|c| !c.from_list);
            let actions = if confirming {
                let p = path.clone();
                div()
                    .flex()
                    .gap_2()
                    .items_center()
                    .child(format!("delete {} permanently? this cannot be undone.", bytes(size_)))
                    .child(self.btn("d-forever", "delete forever", true, !busy, cx).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.start_removal(vec![p.clone()], RemoveMode::Delete, cx))))
                    .child(self.btn("d-cancel", "cancel", false, true, cx).on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.confirm = None;
                        cx.notify();
                    })))
            } else {
                let (p_open, p_reveal, p_trash, p_del) = (path.clone(), path.clone(), path.clone(), path.clone());
                div()
                    .flex()
                    .gap_2()
                    .items_center()
                    .when(is_dir, |d| d.child(self.btn("d-open", "open", false, true, cx).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.go(p_open.clone(), cx)))))
                    .child(
                        self.btn("d-reveal", if cfg!(target_os = "macos") { "reveal in finder" } else { "show in folder" }, false, true, cx)
                            .on_click(cx.listener(move |_, _: &ClickEvent, _, cx| cx.reveal_path(&p_reveal))),
                    )
                    .child(self.btn("d-trash", "move to trash", true, !busy, cx).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.start_removal(vec![p_trash.clone()], RemoveMode::Trash, cx))))
                    .child(div().w(px(28.)))
                    .child(self.btn("d-delete", "delete permanently", false, !busy, cx).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        if this.job.is_none() {
                            this.confirm = Some(Confirm { paths: vec![p_del.clone()], size: size_, from_list: false });
                            cx.notify();
                        }
                    })))
            };
            return bar.child(main).child(actions);
        }
        if let Some(h) = self.hover.clone() {
            return bar
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .child(div().truncate().child(h.name.clone()))
                        .child(
                            div()
                                .flex()
                                .gap_2()
                                .items_center()
                                .min_w_0()
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_color(dim())
                                .child(div().flex_none().text_color(ink()).font_weight(FontWeight::SEMIBOLD).child(bytes(h.size)))
                                .when(h.is_dir, |d| d.child(format!("· {} files", count(h.items))))
                                .when(h.rec > 0 && h.kind == 0, |d| d.child(format!("· {} rebuildable", bytes(h.rec))))
                                .when(h.kind > 0, |d| d.child(div().bg(ink()).text_color(ground()).px_1().child(model::kind_label(h.kind))).child(model::kind_regen(h.kind))),
                        ),
                )
                .child(div().text_color(dim()).child("click to select · double-click to open"));
        }
        bar.child(div().flex_1().flex().gap(px(20.)).text_color(dim()).child(swatch_row(false, "denser bars = larger")).child(swatch_row(true, "solid white = rebuilt by a tool")))
            .child(div().text_color(dim()).child("esc / backspace to go up"))
    }

    // ---------- right: lists ----------

    fn render_side(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let rec_total: u64 = self.rec.iter().map(|e| e.size).sum();
        let tab = self.tab;
        let tab_btn = |id: &'static str, on: bool| {
            div()
                .id(id)
                .flex_1()
                .min_w_0()
                .h_full()
                .flex()
                .items_center()
                .gap_2()
                .px(px(12.))
                .whitespace_nowrap()
                .overflow_hidden()
                .cursor_pointer()
                .when(on, |d| d.bg(ink()).text_color(ground()))
                .when(!on, |d| d.text_color(dim()).hover(|s| s.text_color(ink())))
        };
        let tabs = div()
            .h(px(32.))
            .flex_none()
            .flex()
            .border_b_1()
            .border_color(rule())
            .child(
                tab_btn("tab-rec", tab == Tab::Reclaim)
                    .child(div().min_w_0().text_ellipsis().overflow_hidden().child("reclaimable"))
                    .child(div().flex_none().font_weight(FontWeight::SEMIBOLD).child(bytes(rec_total)))
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.set_tab(Tab::Reclaim);
                        cx.notify();
                    })),
            )
            .child(div().w(px(1.)).h_full().bg(rule()))
            .child(tab_btn("tab-files", tab == Tab::Files).child("largest files").on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                this.set_tab(Tab::Files);
                cx.notify();
            })));

        let entries = self.entries();
        let mut body = div().flex_1().min_h_0().flex().flex_col().when(self.loading.lists, |d| d.opacity(0.5));

        if entries.is_empty() {
            let msg = if self.loading.lists {
                "loading…"
            } else if tab == Tab::Reclaim {
                "nothing here that a tool can rebuild. check largest files instead."
            } else {
                "no files here."
            };
            body = body.child(div().p(px(12.)).text_color(dim()).child(msg));
        } else {
            let all = entries.iter().all(|e| self.checked.contains(&e.path));
            let noun = if tab == Tab::Reclaim { "folders" } else { "files" };
            let n_entries = entries.len();
            let lit_toggle = self.hovered.as_deref() == Some("group-toggle");
            let toggle = div()
                .id("group-toggle")
                .flex_none()
                .px_1()
                .cursor_pointer()
                .border_1()
                .border_color(rule())
                .when(lit_toggle, |d| d.bg(ink()).text_color(ground()))
                .on_hover(self.hover_listener("group-toggle".into(), cx))
                .child(if self.grouped { "by folder" } else { "flat" })
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                    this.grouped = !this.grouped;
                    cx.notify();
                }));
            let head = div().flex_none().flex().gap(px(10.)).items_center().px(px(12.)).py(px(8.)).border_b_1().border_color(rule()).text_color(dim());
            let head = head.child(checkbox("chk-all", all).on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                if this.job.is_none() {
                    if this.entries().iter().all(|e| this.checked.contains(&e.path)) {
                        this.checked.clear();
                    } else {
                        this.checked = this.entries().iter().map(|e| e.path.clone()).collect();
                    }
                }
                cx.notify();
            })));
            self.flat = Rc::new(self.flatten_list());
            // Folds every folder, or unfolds them when all are folded.
            let folders = self.flat.iter().any(|r| matches!(r, FlatRow::Group { .. }));
            let any_open = self.flat.iter().any(|r| matches!(r, FlatRow::Group { path, .. } if !self.collapsed.contains(path)));
            let lit_fold = self.hovered.as_deref() == Some("fold-all");
            let fold_all = folders.then(|| {
                div()
                    .id("fold-all")
                    .flex_none()
                    .px_1()
                    .cursor_pointer()
                    .border_1()
                    .border_color(rule())
                    .when(lit_fold, |d| d.bg(ink()).text_color(ground()))
                    .on_hover(self.hover_listener("fold-all".into(), cx))
                    .child(if any_open { "collapse all" } else { "expand all" })
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        // Unfold first, so nested folders are listed too.
                        this.collapsed.clear();
                        if any_open {
                            this.collapsed = this.flatten_list().into_iter().filter_map(|r| if let FlatRow::Group { path, .. } = r { Some(path) } else { None }).collect();
                        }
                        cx.notify();
                    }))
            });
            let rows = self.flat.len();
            // Only the rows on screen are built and laid out.
            let list = uniform_list(
                "list",
                rows,
                cx.processor(move |this, range: std::ops::Range<usize>, _, cx| {
                    let flat = this.flat.clone();
                    let hover = this.hover.as_ref().map(|h| h.path.clone());
                    let busy = this.job.is_some();
                    range
                        .filter_map(|i| flat.get(i))
                        .map(|row| match row {
                            FlatRow::Group { path, name, count, total, depth, paths } => {
                                this.folder_header(path, name, *count, *total, *depth, paths, hover.as_ref(), cx).into_any_element()
                            }
                            FlatRow::Item { entry, base, depth } => this.list_row(entry, base, *depth, busy, cx).into_any_element(),
                        })
                        .collect::<Vec<_>>()
                }),
            )
            .track_scroll(&self.list_scroll)
            .flex_1()
            .min_h_0();
            body = body.child(head.child(format!("{n_entries} {noun}")).child(div().flex_1()).children(fold_all).child(toggle)).child(list);
        }

        div()
            .w(px(360.))
            .flex_none()
            .h_full()
            .flex()
            .flex_col()
            .border_l_1()
            .border_color(ink())
            .child(tabs)
            .child(if self.loading.lists { loader(self.spin).into_any_element() } else { div().h(px(3.)).flex_none().into_any_element() })
            .child(body)
            .child(self.render_sidefoot(cx))
    }

    /// The side list as flat rows: nested folders (mirroring the map) or
    /// a plain list, depending on the toggle.
    fn flatten_list(&self) -> Vec<FlatRow> {
        let entries = self.entries();
        if !self.grouped {
            return entries.iter().map(|e| FlatRow::Item { entry: e.clone(), base: self.cur.clone(), depth: 0 }).collect();
        }
        // Nest every row under its parent folders, recursively up to the
        // current folder. Top-level folders follow the map's order, so each
        // one is a frame of the map.
        let mut root = LNode { path: self.cur.clone(), ..Default::default() };
        for e in entries {
            let Ok(rel) = e.path.strip_prefix(&self.cur) else { continue };
            let comps: Vec<_> = rel.components().collect();
            let mut node = &mut root;
            let mut at = self.cur.clone();
            for c in &comps[..comps.len().saturating_sub(1)] {
                at = at.join(c);
                let i = match node.dirs.iter().position(|d| d.path == at) {
                    Some(i) => i,
                    None => {
                        node.dirs.push(LNode { path: at.clone(), name: c.as_os_str().to_string_lossy().to_string(), ..Default::default() });
                        node.dirs.len() - 1
                    }
                };
                node = &mut node.dirs[i];
            }
            node.items.push(e.clone());
        }
        root.finish();
        let order: Vec<PathBuf> = self.view.as_ref().map(|v| v.children.iter().filter(|c| !c.other).map(|c| c.path.clone()).collect()).unwrap_or_default();
        let cur = self.cur.clone();
        root.dirs.sort_by_key(|d| {
            let top = d.path.strip_prefix(&cur).ok().and_then(|r| r.components().next()).map(|c| cur.join(c));
            (top.and_then(|t| order.iter().position(|o| *o == t)).unwrap_or(usize::MAX), std::cmp::Reverse(d.total))
        });
        let mut out = Vec::new();
        self.flatten_node(&root, 0, &order, &mut out);
        out
    }

    fn flatten_node(&self, node: &LNode, depth: usize, order: &[PathBuf], out: &mut Vec<FlatRow>) {
        enum Item<'a> {
            Dir(&'a LNode),
            Row(&'a Entry),
        }
        let mut items: Vec<(u64, Item)> = node.dirs.iter().map(|d| (d.total, Item::Dir(d))).collect();
        items.extend(node.items.iter().map(|e| (e.size, Item::Row(e))));
        if depth > 0 {
            items.sort_by_key(|(s, _)| std::cmp::Reverse(*s));
        } else {
            // Top level follows the map: each folder or row sits where its
            // block sits on the map.
            let cur = &self.cur;
            items.sort_by_key(|(s, it)| {
                let p = match it {
                    Item::Dir(d) => &d.path,
                    Item::Row(e) => &e.path,
                };
                let top = p.strip_prefix(cur).ok().and_then(|r| r.components().next()).map(|c| cur.join(c));
                (top.and_then(|t| order.iter().position(|o| *o == t)).unwrap_or(usize::MAX), std::cmp::Reverse(*s))
            });
        }
        for (_, it) in items {
            match it {
                Item::Row(e) => out.push(FlatRow::Item { entry: e.clone(), base: node.path.clone(), depth }),
                Item::Dir(d) => {
                    out.push(FlatRow::Group { path: d.path.clone(), name: d.name.clone(), count: d.count, total: d.total, depth, paths: Rc::new(d.all_paths()) });
                    if !self.collapsed.contains(&d.path) {
                        self.flatten_node(d, depth + 1, order, out);
                    }
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn folder_header(
        &self,
        path: &Path,
        name: &str,
        count: usize,
        total: u64,
        depth: usize,
        paths: &Rc<Vec<PathBuf>>,
        hover: Option<&PathBuf>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let gp = path.to_path_buf();
        let open = !self.collapsed.contains(&gp);
        let lit = self.list_hover.as_ref() == Some(&gp) || self.sel.as_ref() == Some(&gp) || hover.is_some_and(|h| h.starts_with(&gp));
        let all_on = paths.iter().all(|p| self.checked.contains(p));
        let (fg, bg) = if lit { (ground(), ink()) } else { (ink(), ground()) };
        let key = gp.display().to_string();
        let (hv, rc, fold, sel_p, chk_paths) = (gp.clone(), gp.clone(), gp.clone(), gp.clone(), paths.clone());
        let head = div()
            .id(SharedString::from(format!("grp-{key}")))
            .on_mouse_down(MouseButton::Right, cx.listener(move |this, e: &MouseDownEvent, _, cx| this.open_menu(rc.clone(), e.position, cx)))
            .w_full()
            .h(px(ROW_H))
            .flex()
            .items_center()
            .gap(px(10.))
            .pl(px(12. + depth as f32 * 14.))
            .pr(px(12.))
            .border_b_1()
            .border_color(if depth == 0 { ink() } else { rule() })
            .bg(bg)
            .text_color(fg)
            .on_hover(cx.listener(move |this, on: &bool, _, cx| {
                if *on {
                    this.list_hover = Some(hv.clone());
                } else if this.list_hover.as_ref() == Some(&hv) {
                    this.list_hover = None;
                }
                cx.notify();
            }));
        let head = head.child(checkbox(format!("chk-grp-{key}"), all_on).when(lit, |x| x.border_color(ground())).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
            if this.job.is_none() {
                if chk_paths.iter().all(|p| this.checked.contains(p)) {
                    for p in chk_paths.iter() {
                        this.checked.remove(p);
                    }
                } else {
                    this.checked.extend(chk_paths.iter().cloned());
                }
            }
            cx.notify();
        })));
        let weight = if depth == 0 { FontWeight::SEMIBOLD } else { FontWeight::NORMAL };
        head.child(
            div()
                .id(SharedString::from(format!("grp-fold-{key}")))
                .flex_none()
                .w(px(10.))
                .cursor_pointer()
                .child(if open { "▾" } else { "▸" })
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    if !this.collapsed.remove(&fold) {
                        this.collapsed.insert(fold.clone());
                    }
                    cx.notify();
                })),
        )
        .child(
            div()
                .id(SharedString::from(format!("grp-name-{key}")))
                .flex_1()
                .min_w_0()
                .flex()
                .gap_2()
                .cursor_pointer()
                .child(div().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis_start().font_weight(weight).child(format!("{name}/")))
                .child(div().flex_none().opacity(0.62).child(format!("{count}")))
                .on_click(cx.listener(move |this, e: &ClickEvent, _, cx| {
                    if e.click_count() >= 2 {
                        this.go(sel_p.clone(), cx);
                    } else {
                        this.select(sel_p.clone(), cx);
                    }
                    cx.notify();
                })),
        )
        .child(div().flex_none().font_weight(weight).child(bytes(total)))
    }

    fn list_row(&self, e: &Entry, base: &Path, depth: usize, busy: bool, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let p = e.path.clone();
        let lit = self.sel.as_ref() == Some(&p) || self.list_hover.as_ref() == Some(&p) || self.hover.as_ref().is_some_and(|h| h.path == p);
        let shown = e.path.strip_prefix(base).map(|r| r.display().to_string()).unwrap_or_else(|_| e.path.display().to_string());
        let (head, last) = match shown.rsplit_once('/') {
            Some((h, l)) => (format!("{h}/"), l.to_string()),
            None => (String::new(), shown.clone()),
        };
        let removing = busy && self.checked.contains(&p);
        let key = p.display().to_string();
        let (hv, rc, chk, sel_p) = (p.clone(), p.clone(), p.clone(), p.clone());
        let row = div()
            .id(SharedString::from(format!("li-{key}")))
            .on_mouse_down(MouseButton::Right, cx.listener(move |this, e: &MouseDownEvent, _, cx| this.open_menu(rc.clone(), e.position, cx)))
            .w_full()
            .h(px(ROW_H))
            .flex()
            .items_center()
            .gap(px(10.))
            .pl(px(12. + depth as f32 * 14.))
            .pr(px(12.))
            .border_b_1()
            .border_color(rgba_rule_soft())
            .when(lit, |d| d.bg(ink()).text_color(ground()))
            .when(removing, |d| d.opacity(0.38))
            .on_hover(cx.listener(move |this, on: &bool, _, cx| {
                if *on {
                    this.list_hover = Some(hv.clone());
                } else if this.list_hover.as_ref() == Some(&hv) {
                    this.list_hover = None;
                }
                cx.notify();
            }));
        let row = row.child(checkbox(format!("chk-{key}"), self.checked.contains(&p)).when(lit, |d| d.border_color(ground())).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
            if this.job.is_none() && !this.checked.remove(&chk) {
                this.checked.insert(chk.clone());
            }
            cx.notify();
        })));
        let sub = if self.tab == Tab::Reclaim { model::kind_label(e.kind).to_string() } else { String::new() };
        row.child(
            div()
                .id(SharedString::from(format!("row-{key}")))
                .flex_1()
                .min_w_0()
                .flex()
                .items_center()
                .gap(px(10.))
                .h_full()
                .cursor_pointer()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .justify_center()
                        .child(
                            div()
                                .flex()
                                .min_w_0()
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .child(div().min_w_0().overflow_hidden().text_ellipsis_start().opacity(0.62).child(head))
                                .child(div().flex_none().child(last)),
                        )
                        .when(!sub.is_empty(), |d| d.child(div().text_size(px(11.)).line_height(px(14.)).opacity(0.62).child(sub))),
                )
                .child(div().flex_none().child(bytes(e.size)))
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.select(sel_p.clone(), cx);
                    cx.notify();
                })),
        )
    }

    fn render_sidefoot(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let foot = div().flex_none().flex().flex_col().gap_2().p(px(12.)).border_t_1().border_color(ink());

        // Removal in progress: live progress, the window stays usable.
        if let Some(job) = self.job.clone().filter(|j| !j.trash) {
            let freed = job.freed.min(job.total_bytes);
            let frac = if job.total_bytes > 0 { freed as f32 / job.total_bytes as f32 } else { job.done_items as f32 / job.total_items.max(1) as f32 };
            let verb = if job.mode == RemoveMode::Trash { "moving to trash" } else { "deleting" };
            return foot
                .child(
                    div()
                        .flex()
                        .justify_between()
                        .child(format!("{verb} {}/{}", (job.done_items + 1).min(job.total_items), job.total_items))
                        .child(div().font_weight(FontWeight::SEMIBOLD).child(format!("{} of {}", bytes(freed), bytes(job.total_bytes)))),
                )
                .child(progress_cells(frac))
                .child(div().text_color(dim()).overflow_hidden().whitespace_nowrap().text_ellipsis_start().child(if job.current.is_empty() { " ".to_string() } else { job.current.clone() }))
                .child(self.btn("job-stop", if job.stopping { "stopping after this item" } else { "stop" }, false, !job.stopping, cx).w_full().on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                    if let Some(j) = this.job.as_mut() {
                        j.stopping = true;
                    }
                    this.engine.send(Request::CancelRemove);
                    cx.notify();
                })));
        }

        let foot = foot.children(self.notice.clone().map(|n| div().text_color(dim()).child(n)));
        let checked_size: u64 = self.entries().iter().filter(|e| self.checked.contains(&e.path)).map(|e| e.size).sum();
        let n = self.checked.len();
        if let Some(c) = self.confirm.clone().filter(|c| c.from_list) {
            return foot
                .child(format!("delete {} {} ({}) permanently? this cannot be undone.", c.paths.len(), if self.tab == Tab::Reclaim { "folders" } else { "files" }, bytes(c.size)))
                .child(
                    div()
                        .flex()
                        .gap_2()
                        .child(self.btn("l-forever", "delete forever", true, true, cx).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.start_removal(c.paths.clone(), RemoveMode::Delete, cx))))
                        .child(self.btn("l-cancel", "cancel", false, true, cx).on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                            this.confirm = None;
                            cx.notify();
                        }))),
                );
        }
        foot.child(div().flex().justify_between().text_color(dim()).child(format!("{n} selected")).child(div().text_color(ink()).font_weight(FontWeight::SEMIBOLD).child(bytes(checked_size))))
            .child(self.btn("l-trash", if n > 0 { format!("move {n} to trash") } else { "move to trash".into() }, true, n > 0, cx).w_full().py(px(8.)).on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                let paths: Vec<PathBuf> = this.checked.iter().cloned().collect();
                this.start_removal(paths, RemoveMode::Trash, cx);
            })))
            .child(div().h(px(14.)))
            .child(self.btn("l-delete", "delete permanently", false, n > 0, cx).w_full().on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                if !this.checked.is_empty() && this.job.is_none() {
                    this.confirm = Some(Confirm { paths: this.checked.iter().cloned().collect(), size: checked_size, from_list: true });
                    cx.notify();
                }
            })))
    }

    // ---------- context menu ----------

    /// The right-click menu for a map tile or list row.
    fn render_menu(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (at, path) = self.menu.clone()?;
        let busy = self.job.is_some();
        let info = self.selected.clone().filter(|s| s.path == path);
        let title = match &info {
            Some(i) => format!("{} · {}", i.name, bytes(i.size)),
            None => path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default(),
        };
        let is_dir = info.as_ref().map(|i| i.is_dir).unwrap_or(true);
        let (p_open, p_reveal) = (path.clone(), path.clone());
        let mut menu = div()
            .id("ctx-menu")
            .occlude()
            .w(px(250.))
            .flex()
            .flex_col()
            .py_1()
            .bg(ground())
            .border_1()
            .border_color(ink())
            .text_color(ink())
            .font_family(theme::FONT)
            .text_size(px(12.))
            .on_mouse_down_out(cx.listener(|this, _: &MouseDownEvent, _, cx| {
                this.menu = None;
                cx.notify();
            }))
            .child(div().px(px(10.)).py_1().text_color(dim()).truncate().child(title))
            .child(div().h(px(1.)).bg(rule()).my_1());
        if is_dir {
            menu = menu.child(self.menu_item("m-open", Icon::None, "open", "", true, cx).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                this.menu = None;
                this.go(p_open.clone(), cx);
                cx.notify();
            })));
        }
        let reveal = if cfg!(target_os = "macos") { "reveal in finder" } else { "show in folder" };
        menu = menu
            .child(self.menu_item("m-reveal", Icon::None, reveal, "", true, cx).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                this.menu = None;
                cx.reveal_path(&p_reveal);
                cx.notify();
            })))
            .child(div().h(px(1.)).bg(rule()).my_1())
            .child(self.menu_item("m-trash", Icon::Trash, "move to trash", "⌦", !busy, cx).on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.trash_selected(cx))))
            .child(self.menu_item("m-delete", Icon::Delete, "delete permanently…", "⇧⌦", !busy, cx).on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.delete_selected(cx))));
        Some(deferred(anchored().anchor(Anchor::TopLeft).position(at).snap_to_window_with_margin(px(8.)).child(menu)).priority(1).into_any_element())
    }

    fn menu_item(&self, id: &'static str, icon: Icon, title: &'static str, keys: &'static str, enabled: bool, cx: &mut Context<Self>) -> Stateful<Div> {
        let lit = enabled && self.hovered.as_deref() == Some(id);
        let color = if !enabled {
            dim()
        } else if lit {
            ground()
        } else {
            ink()
        };
        let row = div()
            .id(id)
            .flex()
            .items_center()
            .gap(px(10.))
            .px(px(10.))
            .py(px(5.))
            .text_color(color)
            .when(lit, |d| d.bg(ink()))
            .child(icon_el(icon, color))
            .child(div().flex_1().child(title))
            .child(div().opacity(0.62).child(keys));
        if enabled { row.cursor_pointer().on_hover(self.hover_listener(id.into(), cx)) } else { row }
    }
}

fn rgba_rule_soft() -> Rgba {
    gpui::rgba(0xffffff1a)
}

fn checkbox(id: impl Into<SharedString>, on: bool) -> Stateful<Div> {
    div().id(id.into()).w(px(12.)).h(px(12.)).flex_none().border_1().border_color(ink()).cursor_pointer().when(on, |d| d.bg(ink()))
}

fn swatch_row(solid: bool, title: &'static str) -> Div {
    let sw = div().w(px(22.)).h(px(10.)).border_1().border_color(ink()).flex_none();
    let sw = if solid { sw.bg(ink()) } else { sw.child(canvas(|_, _, _| {}, |b, _, window, _| hatch(window, b, 3.0, ink())).size_full()) };
    div().flex().items_center().gap_2().whitespace_nowrap().child(sw).child(text(title))
}

/// A row of cells filled left to right: the removal progress bar.
fn progress_cells(frac: f32) -> impl IntoElement {
    canvas(|_, _, _| {}, move |b, _, window, _| {
        let w: f32 = b.size.width.into();
        let n = ((w + 2.0) / 8.0).floor().max(1.0) as usize;
        let filled = (frac.clamp(0.0, 1.0) * n as f32).round() as usize;
        for i in 0..n {
            let cb = Bounds::new(point(b.origin.x + px(i as f32 * 8.0), b.origin.y), size(px(6.0), px(10.0)));
            if i < filled {
                window.paint_quad(fill(cb, ink()));
            } else {
                window.paint_quad(fill(Bounds::new(point(cb.origin.x + px(2.5), cb.origin.y + px(4.5)), size(px(1.), px(1.))), rule()));
            }
        }
    })
    .w_full()
    .h(px(10.))
}

// ---------- treemap painting ----------

#[derive(Clone)]
struct Tile {
    b: Bounds<Pixels>,
    node: ViewNode,
    /// A folder frame with its children drawn inside.
    frame: bool,
    /// The frame this tile sits in, for second-level tiles.
    parent: Option<PathBuf>,
    pitch: f32,
}

const HEAD: f32 = 18.0;
const PAD: f32 = 3.0;

fn layout_map(view: &ViewNode, b: Bounds<Pixels>) -> Vec<Tile> {
    let (ox, oy): (f32, f32) = (b.origin.x.into(), b.origin.y.into());
    let (w, h): (f32, f32) = (b.size.width.into(), b.size.height.into());
    let leaves_max = view
        .children
        .iter()
        .flat_map(|c| if c.children.is_empty() { vec![c.size] } else { c.children.iter().map(|k| k.size).collect() })
        .max()
        .unwrap_or(1)
        .max(1);
    let pitch = |s: u64| 2.0 + ((1.0 - (s as f64 / leaves_max as f64).sqrt()) * 9.0).round() as f32;
    let to_b = |r: Rect| Bounds::new(point(px(ox + r.x), px(oy + r.y)), size(px(r.w), px(r.h)));
    let mut out = Vec::new();
    let sizes: Vec<u64> = view.children.iter().map(|c| c.size).collect();
    for (top, r) in view.children.iter().zip(squarify(&sizes, Rect { x: 0., y: 0., w, h })) {
        if r.w <= 0.5 || r.h <= 0.5 {
            continue;
        }
        let nested = !top.children.is_empty() && r.w > 40. && r.h > HEAD + 16.;
        out.push(Tile { b: to_b(r), node: top.clone(), frame: nested, parent: None, pitch: pitch(top.size) });
        if nested {
            let inner = Rect { x: r.x + PAD, y: r.y + HEAD, w: r.w - PAD * 2., h: r.h - HEAD - PAD };
            let ks: Vec<u64> = top.children.iter().map(|c| c.size).collect();
            for (k, kr) in top.children.iter().zip(squarify(&ks, inner)) {
                if kr.w > 0.5 && kr.h > 0.5 {
                    out.push(Tile { b: to_b(kr), node: k.clone(), frame: false, parent: Some(top.path.clone()), pitch: pitch(k.size) });
                }
            }
        }
    }
    out
}

fn with_alpha(c: Rgba, a: f32) -> Rgba {
    Rgba { a: c.a * a, ..c }
}

/// Paint one line of 11px text at `origin`, cut to `max_w`, on a backing.
fn paint_label(window: &mut Window, cx: &mut App, s: &str, origin: Point<Pixels>, max_w: f32, fg: Rgba, bg: Rgba) -> f32 {
    const CHAR: f32 = 6.65;
    let fit = ((max_w - 6.0) / CHAR).floor().max(0.0) as usize;
    if fit == 0 {
        return 0.0;
    }
    let count = s.chars().count();
    let shown: String = if count > fit {
        s.chars().take(fit.saturating_sub(1)).chain(std::iter::once('…')).collect()
    } else {
        s.to_string()
    };
    let run = TextRun { len: shown.len(), font: font(theme::FONT), color: fg.into(), background_color: None, underline: None, strikethrough: None };
    let line = window.text_system().shape_line(shown.into(), px(11.), &[run], None);
    let lw: f32 = line.width.into();
    window.paint_quad(fill(Bounds::new(origin, size(px(lw + 6.), px(14.))), bg));
    let _ = line.paint(point(origin.x + px(3.), origin.y), px(14.), gpui::TextAlign::Left, None, window, cx);
    lw + 6.0
}

/// Paint the treemap. `chain` is the focused item and its ancestors (from a
/// selection or a hovered list row): the innermost tile on it is outlined,
/// and everything outside it dims.
fn paint_map(tiles: &[Tile], chain: &[PathBuf], window: &mut Window, cx: &mut App) {
    let target = tiles
        .iter()
        .filter(|t| !t.node.other && chain.contains(&t.node.path))
        .max_by_key(|t| (t.parent.is_some(), !t.frame))
        .map(|t| t.node.path.clone());
    for t in tiles {
        let n = &t.node;
        let b = t.b;
        let (w, h): (f32, f32) = (b.size.width.into(), b.size.height.into());
        let sel = !n.other && target.as_ref() == Some(&n.path);
        let bright = match &target {
            None => true,
            Some(g) => sel || t.parent.as_ref() == Some(g),
        };
        let a = if bright || t.frame { 1.0 } else { 0.38 };
        let white = with_alpha(ink(), a);
        if t.frame {
            window.paint_quad(gpui::outline(b, ink(), gpui::BorderStyle::Solid));
            if sel {
                window.paint_quad(gpui::outline(b.dilate(px(-1.)), ink(), gpui::BorderStyle::Solid));
            }
            let used = paint_label(window, cx, &n.name, point(b.origin.x + px(4.), b.origin.y + px(2.)), w - 100., ink(), ground());
            if w > 150. && used > 0.0 {
                let s = bytes(n.size);
                let sw = s.len() as f32 * 6.65 + 6.;
                paint_label(window, cx, &s, point(b.origin.x + px(w - 4. - sw), b.origin.y + px(2.)), sw + 1., dim(), ground());
            }
            continue;
        }
        // Leaf body, inset 1px so neighbours read as separate cells.
        let inner = b.dilate(px(-1.));
        let rec_frac = if n.size > 0 { n.rec as f32 / n.size as f32 } else { 0.0 };
        if n.kind > 0 {
            window.paint_quad(fill(inner, white));
        } else if n.other {
            hatch_h(window, inner, 4.0, with_alpha(inert(), a));
        } else {
            hatch(window, inner, t.pitch, white);
            if rec_frac > 0.0 {
                let ih: f32 = inner.size.height.into();
                let bh = if (1.0 - rec_frac) * ih < 4.0 { ih } else { ih * rec_frac };
                window.paint_quad(fill(
                    Bounds::new(point(inner.origin.x, inner.origin.y + px(ih - bh)), size(inner.size.width, px(bh))),
                    white,
                ));
            }
        }
        if sel {
            window.paint_quad(gpui::outline(b.dilate(px(2.)), ink(), gpui::BorderStyle::Solid));
            window.paint_quad(gpui::outline(b.dilate(px(1.)), ground(), gpui::BorderStyle::Solid));
        }
        if w > 64. && h > 34. {
            let solid = n.kind > 0;
            let (fg, bg) = if solid { (with_alpha(ground(), 1.0), white) } else { (white, ground()) };
            paint_label(window, cx, &n.name, point(b.origin.x + px(4.), b.origin.y + px(3.)), w - 10., fg, bg);
            let on_band = !solid && rec_frac > 0.0;
            let (sfg, sbg) = if solid || on_band { (ground(), white) } else { (white, ground()) };
            paint_label(window, cx, &bytes(n.size), point(b.origin.x + px(4.), b.origin.y + px(h - 17.)), w - 10., sfg, sbg);
        }
    }
}

// ---------- nested list ----------

/// A folder in the nested side list.
#[derive(Default)]
struct LNode {
    path: PathBuf,
    name: String,
    dirs: Vec<LNode>,
    items: Vec<Entry>,
    total: u64,
    count: usize,
}

impl LNode {
    /// Fold single-folder chains into one header (a/b/c) and add up totals.
    fn finish(&mut self) {
        for d in &mut self.dirs {
            while d.items.is_empty() && d.dirs.len() == 1 {
                let child = d.dirs.pop().unwrap();
                d.name = format!("{}/{}", d.name, child.name);
                d.path = child.path;
                d.dirs = child.dirs;
                d.items = child.items;
            }
            d.finish();
        }
        self.total = self.items.iter().map(|e| e.size).sum::<u64>() + self.dirs.iter().map(|d| d.total).sum::<u64>();
        self.count = self.items.len() + self.dirs.iter().map(|d| d.count).sum::<usize>();
    }

    fn all_paths(&self) -> Vec<PathBuf> {
        let mut v: Vec<PathBuf> = self.items.iter().map(|e| e.path.clone()).collect();
        for d in &self.dirs {
            v.extend(d.all_paths());
        }
        v
    }
}

/// One row of the virtualized side list.
enum FlatRow {
    Group { path: PathBuf, name: String, count: usize, total: u64, depth: usize, paths: Rc<Vec<PathBuf>> },
    Item { entry: Entry, base: PathBuf, depth: usize },
}

/// Every list row has the same height, so the list can be virtualized.
const ROW_H: f32 = 40.0;

// ---------- icons ----------

#[derive(Clone, Copy)]
enum Icon {
    None,
    Trash,
    Delete,
}

/// 12px line icons drawn in code, one 1px stroke weight.
fn icon_el(icon: Icon, color: Rgba) -> impl IntoElement {
    canvas(|_, _, _| {}, move |b, _, window, _| {
        let (x, y) = (b.origin.x, b.origin.y);
        let line = |window: &mut Window, pts: &[(f32, f32)]| {
            let mut p = PathBuilder::stroke(px(1.));
            for (i, (a, c)) in pts.iter().enumerate() {
                let pt = point(x + px(*a), y + px(*c));
                if i == 0 { p.move_to(pt) } else { p.line_to(pt) }
            }
            if let Ok(path) = p.build() {
                window.paint_path(path, color);
            }
        };
        match icon {
            Icon::None => {}
            Icon::Trash | Icon::Delete => {
                line(window, &[(1.0, 3.5), (11.0, 3.5)]); // lid
                line(window, &[(4.5, 3.5), (4.5, 1.5), (7.5, 1.5), (7.5, 3.5)]); // handle
                line(window, &[(2.5, 3.5), (3.0, 11.5), (9.0, 11.5), (9.5, 3.5)]); // can
                if matches!(icon, Icon::Trash) {
                    line(window, &[(5.0, 5.5), (5.0, 9.5)]);
                    line(window, &[(7.0, 5.5), (7.0, 9.5)]);
                } else {
                    line(window, &[(4.5, 5.5), (7.5, 9.5)]);
                    line(window, &[(7.5, 5.5), (4.5, 9.5)]);
                }
            }
        }
    })
    .w(px(12.))
    .h(px(12.))
    .flex_none()
}
