//! State and input handling for the terminal UI. Mirrors the window: the
//! engine does all the work, every request is answered asynchronously, and
//! each pane keeps its own loading state.

use crate::conn::{Conn, Msg};
use freedom::index::Saved;
use freedom::model::{Entry, NodeInfo, ViewNode, Volume};
use freedom::proto::{Event, JobProgress, RemoveMode, Reply, Request, ScanProgress, Summary};
use ratatui::crossterm::event::{Event as TermEvent, KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use ratatui::layout::Rect;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc::Sender;
use std::time::{Instant, SystemTime};

#[derive(Clone, Copy, PartialEq)]
pub enum Phase {
    Start,
    Scanning,
    Ready,
}

#[derive(Clone, Copy, PartialEq)]
pub enum Pane {
    Side,
    Map,
    List,
}

#[derive(Clone, Copy, PartialEq)]
pub enum Tab {
    Reclaim,
    Files,
}

/// A question that blocks input until answered.
pub enum Modal {
    /// Delete these paths permanently?
    Delete { paths: Vec<PathBuf>, size: u64 },
    EmptyTrash,
    /// Type a folder to scan.
    OpenPath(String),
    Help,
}

/// What a pending request was for.
enum Pend {
    Hello,
    Trash,
    Access,
    Volume,
    Volumes,
    View(PathBuf),
    Here(PathBuf),
    Lists(PathBuf),
    Sel(PathBuf),
    Remove,
    EmptyTrash,
}

#[derive(Default)]
pub struct Loading {
    pub boot: bool,
    pub view: bool,
    pub lists: bool,
    pub info: bool,
    pub trash: bool,
}

/// One target in the left pane.
pub struct Target {
    pub name: String,
    pub path: PathBuf,
    pub meta: String,
    pub usage: Option<f32>,
}

/// One row of the right pane.
#[derive(Clone)]
pub enum Row {
    Group { path: PathBuf, name: String, count: usize, total: u64, depth: usize, paths: Vec<PathBuf> },
    Item { entry: Entry, base: PathBuf, depth: usize },
}

impl Row {
    pub fn path(&self) -> &Path {
        match self {
            Row::Group { path, .. } => path,
            Row::Item { entry, .. } => &entry.path,
        }
    }
}

/// A tile laid out on the map, in terminal cells.
#[derive(Clone)]
pub struct Tile {
    pub area: Rect,
    pub node: ViewNode,
    pub frame: bool,
    pub parent: Option<PathBuf>,
}

pub struct App {
    conn: Conn,
    #[allow(dead_code)]
    tx: Sender<Msg>,
    pending: HashMap<u64, Pend>,
    pub quit: bool,
    pub tick: u64,

    pub phase: Phase,
    pub focus: Pane,
    pub loading: Loading,
    pub modal: Option<Modal>,
    pub notice: Option<String>,

    pub home: Option<PathBuf>,
    pub volumes: Vec<Volume>,
    pub indexes: Vec<Saved>,
    pub access: bool,
    pub trash: Option<(u64, u64)>,
    pub opening: Option<PathBuf>,

    pub scan_path: PathBuf,
    pub snap: ScanProgress,

    pub summary: Option<Summary>,
    pub volume: Option<Volume>,
    pub refreshing: bool,
    pub watching: bool,
    pub updated: Option<SystemTime>,

    pub cur: PathBuf,
    pub view: Option<ViewNode>,
    pub here: Option<NodeInfo>,
    pub sel: Option<PathBuf>,
    pub selected: Option<NodeInfo>,
    pub hover: Option<PathBuf>,
    pub tab: Tab,
    pub rec: Vec<Entry>,
    pub files: Vec<Entry>,
    pub checked: BTreeSet<PathBuf>,
    pub grouped: bool,
    pub collapsed: HashSet<PathBuf>,
    pub job: Option<JobProgress>,
    nav_back: Vec<PathBuf>,
    nav_fwd: Vec<PathBuf>,

    pub side_cursor: usize,
    pub list_cursor: usize,
    pub list_offset: usize,

    // Filled in while drawing, used for mouse hits and map navigation.
    pub targets: Vec<Target>,
    pub side_rows: Vec<(Rect, usize)>,
    pub tiles: Vec<Tile>,
    pub rows: Vec<Row>,
    pub list_area: Rect,
    last_click: Option<(Instant, u16, u16)>,
}

impl App {
    pub fn new(conn: Conn, tx: Sender<Msg>) -> Self {
        let mut app = Self {
            conn,
            tx,
            pending: HashMap::new(),
            quit: false,
            tick: 0,
            phase: Phase::Start,
            focus: Pane::Side,
            loading: Loading { boot: true, trash: true, ..Default::default() },
            modal: None,
            notice: None,
            home: None,
            volumes: Vec::new(),
            indexes: Vec::new(),
            access: true,
            trash: None,
            opening: None,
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
            grouped: true,
            collapsed: HashSet::new(),
            job: None,
            nav_back: Vec::new(),
            nav_fwd: Vec::new(),
            side_cursor: 0,
            list_cursor: 0,
            list_offset: 0,
            targets: Vec::new(),
            side_rows: Vec::new(),
            tiles: Vec::new(),
            rows: Vec::new(),
            list_area: Rect::default(),
            last_click: None,
        };
        app.call(Request::Hello, Pend::Hello);
        app.load_trash();
        app
    }

    fn call(&mut self, req: Request, pend: Pend) {
        // Only the newest reply of each kind counts: the engine answers in any
        // order, and an older one would show old data.
        self.pending.retain(|_, p| std::mem::discriminant(p) != std::mem::discriminant(&pend));
        let id = self.conn.call(req);
        self.pending.insert(id, pend);
    }

    pub fn root(&self) -> Option<&Path> {
        self.summary.as_ref().map(|s| s.root.as_path())
    }

    pub fn spinner(&self) -> char {
        const F: [char; 10] = ['⠋', '⠙', '⠹', '⠸', '⠼', '⠴', '⠦', '⠧', '⠇', '⠏'];
        F[(self.tick % 10) as usize]
    }

    pub fn active_root(&self) -> Option<PathBuf> {
        self.opening.clone().or_else(|| match self.phase {
            Phase::Start => None,
            Phase::Scanning => Some(self.scan_path.clone()),
            Phase::Ready => self.root().map(Path::to_path_buf),
        })
    }

    fn load_trash(&mut self) {
        self.loading.trash = true;
        self.call(Request::Trash, Pend::Trash);
    }

    fn load_volume(&mut self) {
        if let Some(r) = self.root().map(Path::to_path_buf) {
            self.call(Request::VolumeFor(r), Pend::Volume);
        }
        self.call(Request::Volumes, Pend::Volumes);
    }

    // ---------- messages ----------

    pub fn handle(&mut self, msg: Msg) {
        match msg {
            Msg::Tick => {
                self.tick += 1;
                // Every few seconds, until Full Disk Access is granted.
                if !self.access && self.tick % 33 == 0 {
                    self.call(Request::Access, Pend::Access);
                }
            }
            Msg::Input(ev) => self.on_input(ev),
            Msg::Reply(id, r) => {
                if let Some(p) = self.pending.remove(&id) {
                    self.on_reply(p, r);
                }
            }
            Msg::Event(ev) => self.on_event(ev),
            // An engine that was already replaced also reports its end.
            Msg::EngineDied(id) if id != self.conn.id => {}
            Msg::EngineDied(_) => {
                self.pending.clear();
                self.job = None;
                self.notice = Some("the engine restarted".into());
                self.conn.restart();
                // Ask again for what the old engine never answered.
                if self.loading.boot {
                    self.call(Request::Hello, Pend::Hello);
                }
                self.load_trash();
                let again = self.opening.clone().or_else(|| self.root().map(Path::to_path_buf)).or_else(|| (self.phase == Phase::Scanning).then(|| self.scan_path.clone()));
                if let Some(r) = again {
                    self.open_target(r, false);
                }
            }
        }
    }

    fn on_reply(&mut self, p: Pend, r: Reply) {
        match (p, r) {
            (Pend::Hello, Reply::Hello { home, volumes, indexes, access }) => {
                self.loading.boot = false;
                self.home = home;
                self.volumes = volumes;
                self.indexes = indexes;
                self.access = access;
            }
            (Pend::Hello, _) => self.loading.boot = false,
            (Pend::Trash, r) => {
                self.loading.trash = false;
                if let Reply::Trash(t) = r {
                    self.trash = t;
                }
            }
            (Pend::Access, Reply::Access(a)) => self.access = a,
            (Pend::Volume, Reply::Volume(v)) => self.volume = v,
            (Pend::Volumes, Reply::Volumes(v)) => self.volumes = v,
            (Pend::View(p), r) if p == self.cur => {
                self.loading.view = false;
                match r {
                    Reply::View(v) => self.view = Some(v),
                    Reply::Missing => self.cur_missing(),
                    _ => {}
                }
            }
            (Pend::Here(p), Reply::Info(i)) if p == self.cur => self.here = Some(i),
            (Pend::Lists(p), r) if p == self.cur => {
                self.loading.lists = false;
                if let Reply::Lists { rec, files } = r {
                    self.rec = rec;
                    self.files = files;
                    let mut checked = std::mem::take(&mut self.checked);
                    checked.retain(|c| self.entries().iter().any(|e| &e.path == c));
                    self.checked = checked;
                }
            }
            (Pend::Sel(p), r) if self.sel.as_ref() == Some(&p) => {
                self.loading.info = false;
                match r {
                    Reply::Info(i) => self.selected = Some(i),
                    _ => {
                        self.sel = None;
                        self.selected = None;
                    }
                }
            }
            (Pend::Remove | Pend::EmptyTrash, Reply::Error(e)) => {
                self.job = None;
                self.notice = Some(e);
            }
            (Pend::Remove, Reply::Missing) => {
                self.job = None;
                self.notice = Some("nothing to remove: it is already gone".into());
            }
            _ => {}
        }
    }

    fn on_event(&mut self, ev: Event) {
        match ev {
            Event::ScanStarted(p) => {
                self.opening = None;
                self.phase = Phase::Scanning;
                self.scan_path = p.clone();
                self.snap = ScanProgress { root: p, ..Default::default() };
                self.summary = None;
                self.clear_view();
                self.focus = Pane::Map;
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
                let same = self.root() == Some(root.as_path());
                self.summary = Some(summary);
                self.phase = Phase::Ready;
                if same {
                    self.load_panel();
                } else {
                    self.nav_back.clear();
                    self.nav_fwd.clear();
                    self.clear_view();
                    self.focus = Pane::Map;
                    self.open_node(root);
                }
                self.load_volume();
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
                    self.load_panel();
                    self.load_volume();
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
                let mut msg = format!("{removed} {} {verb} · {} freed", if removed == 1 { "item" } else { "items" }, freedom::model::bytes(freed));
                if stopped {
                    msg.push_str(" · stopped");
                }
                if let Some(f) = failed.first() {
                    msg.push_str(&format!(" · {} failed: {f}", failed.len()));
                }
                self.notice = Some(msg);
                self.load_trash();
                self.load_volume();
            }
            Event::Error(e) => {
                self.opening = None;
                self.notice = Some(e);
            }
        }
    }

    // ---------- opening and navigating ----------

    pub fn open_target(&mut self, path: PathBuf, rescan: bool) {
        if self.job.is_some() {
            self.notice = Some("wait for the removal to finish".into());
            return;
        }
        self.notice = None;
        self.modal = None;
        self.opening = Some(path.clone());
        self.conn.call(Request::Open { path, rescan });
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
        self.list_cursor = 0;
        self.list_offset = 0;
    }

    fn open_node(&mut self, path: PathBuf) {
        if self.sel.as_ref().is_some_and(|s| !s.starts_with(&path) || *s == path) {
            self.sel = None;
            self.selected = None;
        }
        self.cur = path;
        self.hover = None;
        self.list_cursor = 0;
        self.list_offset = 0;
        self.load_panel();
    }

    fn load_panel(&mut self) {
        let cur = self.cur.clone();
        self.loading.view = true;
        self.loading.lists = true;
        self.call(Request::View(cur.clone()), Pend::View(cur.clone()));
        self.call(Request::Info(cur.clone()), Pend::Here(cur.clone()));
        self.call(Request::Lists(cur.clone()), Pend::Lists(cur));
        if let Some(s) = self.sel.clone() {
            self.loading.info = true;
            self.call(Request::Info(s.clone()), Pend::Sel(s));
        }
    }

    fn cur_missing(&mut self) {
        let Some(root) = self.root().map(Path::to_path_buf) else { return };
        if self.cur != root {
            let up = self.cur.parent().map(Path::to_path_buf).filter(|p| p.starts_with(&root)).unwrap_or(root);
            self.open_node(up);
        }
    }

    fn go(&mut self, path: PathBuf) {
        if path == self.cur || self.phase != Phase::Ready {
            return;
        }
        self.nav_back.push(self.cur.clone());
        self.nav_fwd.clear();
        self.open_node(path);
    }

    fn step(&mut self, forward: bool) {
        let next = if forward { self.nav_fwd.pop() } else { self.nav_back.pop() };
        if let Some(p) = next {
            if forward {
                self.nav_back.push(self.cur.clone());
            } else {
                self.nav_fwd.push(self.cur.clone());
            }
            self.open_node(p);
        }
    }

    pub fn can_back(&self) -> bool {
        !self.nav_back.is_empty()
    }
    pub fn can_fwd(&self) -> bool {
        !self.nav_fwd.is_empty()
    }

    fn up(&mut self) {
        if self.root().is_some_and(|r| r != self.cur) {
            if let Some(up) = self.cur.parent().map(Path::to_path_buf) {
                self.go(up);
            }
        }
    }

    fn select(&mut self, path: PathBuf) {
        if self.sel.as_ref() == Some(&path) {
            return;
        }
        self.sel = Some(path.clone());
        self.selected = None;
        self.loading.info = true;
        self.call(Request::Info(path.clone()), Pend::Sel(path));
    }

    /// What the map should focus: the list cursor while the list has focus,
    /// otherwise the selection. That item and every folder above it.
    pub fn focus_chain(&self) -> Vec<PathBuf> {
        let p = if self.focus == Pane::List { self.rows.get(self.list_cursor).map(|r| r.path().to_path_buf()) } else { None };
        p.or_else(|| self.hover.clone()).or_else(|| self.sel.clone()).map(|p| p.ancestors().map(Path::to_path_buf).collect()).unwrap_or_default()
    }

    // ---------- removal ----------

    /// The rows of the list on screen.
    pub fn entries(&self) -> &Vec<Entry> {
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

    fn start_removal(&mut self, paths: Vec<PathBuf>, mode: RemoveMode) {
        let root = self.root().map(Path::to_path_buf);
        let paths: Vec<PathBuf> = paths.into_iter().filter(|p| Some(p) != root.as_ref()).collect();
        if self.job.is_some() || paths.is_empty() {
            return;
        }
        let total_bytes = paths.iter().map(|p| self.size_of(p)).sum();
        self.job = Some(JobProgress { mode, trash: false, total_items: paths.len(), total_bytes, done_items: 0, freed: 0, current: String::new(), stopping: false });
        self.notice = None;
        self.modal = None;
        for p in &paths {
            self.checked.remove(p);
        }
        self.call(Request::Remove { paths, mode }, Pend::Remove);
    }

    fn empty_trash(&mut self) {
        if self.job.is_some() {
            return;
        }
        let (b, n) = self.trash.unwrap_or((0, 0));
        self.job = Some(JobProgress { mode: RemoveMode::Delete, trash: true, total_items: n as usize, total_bytes: b, done_items: 0, freed: 0, current: String::new(), stopping: false });
        self.modal = None;
        self.call(Request::EmptyTrash, Pend::EmptyTrash);
    }

    /// The paths a removal key acts on: checked rows in the list, else the
    /// current list row or the map selection. Nothing from the disks pane,
    /// where the selection is not what the cursor points at.
    fn removal_targets(&self) -> Vec<PathBuf> {
        if self.focus == Pane::Side || self.phase != Phase::Ready {
            return Vec::new();
        }
        if self.focus == Pane::List && !self.checked.is_empty() {
            return self.checked.iter().cloned().collect();
        }
        if self.focus == Pane::List {
            if let Some(r) = self.rows.get(self.list_cursor) {
                return match r {
                    Row::Group { paths, .. } => paths.clone(),
                    Row::Item { entry, .. } => vec![entry.path.clone()],
                };
            }
        }
        self.sel.clone().into_iter().collect()
    }

    fn ask_delete(&mut self) {
        let paths = self.removal_targets();
        if paths.is_empty() || self.job.is_some() {
            return;
        }
        let size = paths.iter().map(|p| self.size_of(p)).sum();
        self.modal = Some(Modal::Delete { paths, size });
    }

    // ---------- input ----------

    fn on_input(&mut self, ev: TermEvent) {
        match ev {
            TermEvent::Key(k) if k.kind != KeyEventKind::Release => self.on_key(k),
            TermEvent::Mouse(m) => self.on_mouse(m),
            _ => {}
        }
    }

    fn on_key(&mut self, k: KeyEvent) {
        let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
        if ctrl && k.code == KeyCode::Char('c') {
            self.quit = true;
            return;
        }
        self.notice = None;
        // The keyboard takes over from a pointer resting on the map.
        self.hover = None;
        if let Some(m) = self.modal.take() {
            self.on_modal_key(m, k);
            return;
        }
        match k.code {
            KeyCode::Char('q') => self.quit = true,
            KeyCode::Char('?') => self.modal = Some(Modal::Help),
            KeyCode::Tab => self.cycle_focus(true),
            KeyCode::BackTab => self.cycle_focus(false),
            KeyCode::Char('/') => self.modal = Some(Modal::OpenPath(String::new())),
            KeyCode::Char('r') => {
                if let Some(r) = self.root().map(Path::to_path_buf) {
                    self.open_target(r, true);
                }
            }
            KeyCode::Char('s') if self.phase == Phase::Scanning => {
                self.conn.call(Request::CancelScan);
            }
            KeyCode::Char('E') => {
                if self.job.is_none() && !matches!(self.trash, Some((0, _))) {
                    self.modal = Some(Modal::EmptyTrash);
                }
            }
            KeyCode::Char('[') => self.step(false),
            KeyCode::Char(']') => self.step(true),
            KeyCode::Left if k.modifiers.contains(KeyModifiers::ALT) => self.step(false),
            KeyCode::Right if k.modifiers.contains(KeyModifiers::ALT) => self.step(true),
            KeyCode::Char('x') | KeyCode::Delete if !k.modifiers.contains(KeyModifiers::SHIFT) => {
                let t = self.removal_targets();
                self.start_removal(t, RemoveMode::Trash);
            }
            KeyCode::Char('D') | KeyCode::Delete => self.ask_delete(),
            KeyCode::Char('o') => {
                if let Some(p) = self.removal_targets().into_iter().next() {
                    reveal(&p);
                }
            }
            KeyCode::Char('c') if self.job.is_some() => {
                if let Some(j) = self.job.as_mut() {
                    j.stopping = true;
                }
                self.conn.call(Request::CancelRemove);
            }
            _ => match self.focus {
                Pane::Side => self.side_key(k),
                Pane::Map => self.map_key(k),
                Pane::List => self.list_key(k),
            },
        }
    }

    fn on_modal_key(&mut self, m: Modal, k: KeyEvent) {
        match m {
            Modal::Delete { paths, size } => match k.code {
                KeyCode::Char('y') | KeyCode::Enter => self.start_removal(paths, RemoveMode::Delete),
                KeyCode::Esc | KeyCode::Char('n') => {}
                _ => self.modal = Some(Modal::Delete { paths, size }),
            },
            Modal::EmptyTrash => match k.code {
                KeyCode::Char('y') | KeyCode::Enter => self.empty_trash(),
                KeyCode::Esc | KeyCode::Char('n') => {}
                _ => self.modal = Some(Modal::EmptyTrash),
            },
            Modal::OpenPath(mut s) => match k.code {
                KeyCode::Enter => {
                    let p = resolve(expand_home(s.trim(), self.home.as_deref()));
                    if p.is_dir() {
                        self.open_target(p, false);
                    } else {
                        self.notice = Some(format!("not a folder: {}", p.display()));
                    }
                }
                KeyCode::Esc => {}
                KeyCode::Backspace => {
                    s.pop();
                    self.modal = Some(Modal::OpenPath(s));
                }
                KeyCode::Char(c) => {
                    s.push(c);
                    self.modal = Some(Modal::OpenPath(s));
                }
                _ => self.modal = Some(Modal::OpenPath(s)),
            },
            Modal::Help => {}
        }
    }

    fn cycle_focus(&mut self, fwd: bool) {
        let order = [Pane::Side, Pane::Map, Pane::List];
        let i = order.iter().position(|p| *p == self.focus).unwrap_or(0);
        self.focus = order[(i + if fwd { 1 } else { 2 }) % 3];
        if self.focus == Pane::Map && self.sel.is_none() {
            if let Some(t) = self.tiles.iter().find(|t| !t.node.other) {
                let p = t.node.path.clone();
                self.select(p);
            }
        }
    }

    fn side_key(&mut self, k: KeyEvent) {
        let n = self.targets.len();
        match k.code {
            KeyCode::Up | KeyCode::Char('k') => self.side_cursor = self.side_cursor.saturating_sub(1),
            KeyCode::Down | KeyCode::Char('j') => self.side_cursor = (self.side_cursor + 1).min(n.saturating_sub(1)),
            KeyCode::Enter | KeyCode::Right | KeyCode::Char('l') => {
                if let Some(t) = self.targets.get(self.side_cursor) {
                    let p = t.path.clone();
                    self.open_target(p, false);
                }
            }
            _ => {}
        }
    }

    fn map_key(&mut self, k: KeyEvent) {
        match k.code {
            KeyCode::Enter => {
                if let Some(p) = self.sel.clone() {
                    let is_dir = self.tiles.iter().find(|t| t.node.path == p).map(|t| t.node.is_dir).or(self.selected.as_ref().map(|s| s.is_dir)).unwrap_or(false);
                    if is_dir {
                        self.go(p);
                    }
                }
            }
            KeyCode::Esc | KeyCode::Backspace => {
                let around = self.tiles.iter().find(|t| Some(&t.node.path) == self.sel.as_ref()).and_then(|t| t.parent.clone());
                if let Some(p) = around {
                    self.select(p);
                } else if self.sel.is_some() {
                    self.sel = None;
                    self.selected = None;
                } else {
                    self.up();
                }
            }
            KeyCode::Left | KeyCode::Char('h') => self.move_map(-1, 0),
            KeyCode::Right | KeyCode::Char('l') => self.move_map(1, 0),
            KeyCode::Up | KeyCode::Char('k') => self.move_map(0, -1),
            KeyCode::Down | KeyCode::Char('j') => self.move_map(0, 1),
            _ => {}
        }
    }

    /// Move the map selection to the nearest tile in a direction.
    fn move_map(&mut self, dx: i32, dy: i32) {
        let cands: Vec<&Tile> = self.tiles.iter().filter(|t| !t.node.other).collect();
        if cands.is_empty() {
            return;
        }
        let center = |r: Rect| (r.x as i32 * 2 + r.width as i32, r.y as i32 * 2 + r.height as i32);
        let cur = self.sel.as_ref().and_then(|s| {
            // The innermost tile on the selection's path.
            self.tiles.iter().filter(|t| s.starts_with(&t.node.path) && !t.node.other).max_by_key(|t| (t.parent.is_some(), !t.frame))
        });
        let Some(cur) = cur else {
            let p = cands[0].node.path.clone();
            self.select(p);
            return;
        };
        let (cx, cy) = center(cur.area);
        let best = cands
            .iter()
            .filter(|t| t.node.path != cur.node.path && !t.frame)
            .filter_map(|t| {
                let (tx, ty) = center(t.area);
                let (ddx, ddy) = (tx - cx, ty - cy);
                let along = ddx * dx + ddy * dy;
                if along <= 0 {
                    return None;
                }
                let across = (ddx * dy).abs() + (ddy * dx).abs();
                Some((along + across * 2, t.node.path.clone()))
            })
            .min_by_key(|(score, _)| *score);
        if let Some((_, p)) = best {
            self.select(p);
        }
    }

    fn list_key(&mut self, k: KeyEvent) {
        let n = self.rows.len();
        let page = self.list_area.height.saturating_sub(1).max(1) as usize;
        match k.code {
            KeyCode::Up | KeyCode::Char('k') => self.list_cursor = self.list_cursor.saturating_sub(1),
            KeyCode::Down | KeyCode::Char('j') => self.list_cursor = (self.list_cursor + 1).min(n.saturating_sub(1)),
            KeyCode::PageUp => self.list_cursor = self.list_cursor.saturating_sub(page),
            KeyCode::PageDown => self.list_cursor = (self.list_cursor + page).min(n.saturating_sub(1)),
            KeyCode::Home => self.list_cursor = 0,
            KeyCode::End => self.list_cursor = n.saturating_sub(1),
            KeyCode::Char(' ') => self.toggle_check(self.list_cursor),
            KeyCode::Char('a') if self.job.is_none() => {
                if self.entries().iter().all(|e| self.checked.contains(&e.path)) {
                    self.checked.clear();
                } else {
                    self.checked = self.entries().iter().map(|e| e.path.clone()).collect();
                }
            }
            KeyCode::Char('g') => self.grouped = !self.grouped,
            KeyCode::Char('f') => {
                self.tab = if self.tab == Tab::Reclaim { Tab::Files } else { Tab::Reclaim };
                // Checks do not carry over, so a removal never includes rows
                // that are not on screen.
                self.checked.clear();
                self.list_cursor = 0;
                self.list_offset = 0;
            }
            KeyCode::Left | KeyCode::Char('h') => {
                if let Some(Row::Group { path, .. }) = self.rows.get(self.list_cursor) {
                    self.collapsed.insert(path.clone());
                }
            }
            KeyCode::Right | KeyCode::Char('l') => {
                if let Some(Row::Group { path, .. }) = self.rows.get(self.list_cursor) {
                    self.collapsed.remove(path);
                }
            }
            KeyCode::Enter => match self.rows.get(self.list_cursor).cloned() {
                Some(Row::Group { path, .. }) => {
                    if !self.collapsed.remove(&path) {
                        self.collapsed.insert(path);
                    }
                }
                Some(Row::Item { entry, .. }) => self.select(entry.path),
                None => {}
            },
            KeyCode::Esc | KeyCode::Backspace => self.up(),
            _ => {}
        }
    }

    fn toggle_check(&mut self, i: usize) {
        if self.job.is_some() {
            return;
        }
        match self.rows.get(i).cloned() {
            Some(Row::Group { paths, .. }) => {
                if paths.iter().all(|p| self.checked.contains(p)) {
                    for p in &paths {
                        self.checked.remove(p);
                    }
                } else {
                    self.checked.extend(paths);
                }
            }
            Some(Row::Item { entry, .. }) => {
                if !self.checked.remove(&entry.path) {
                    self.checked.insert(entry.path);
                }
            }
            None => {}
        }
    }

    fn on_mouse(&mut self, m: MouseEvent) {
        let (x, y) = (m.column, m.row);
        let inside = |r: Rect| x >= r.x && x < r.x + r.width && y >= r.y && y < r.y + r.height;
        match m.kind {
            MouseEventKind::Down(MouseButton::Left) => {
                if self.modal.is_some() {
                    return;
                }
                self.notice = None;
                let double = self.last_click.is_some_and(|(t, lx, ly)| t.elapsed().as_millis() < 400 && lx == x && ly == y);
                self.last_click = Some((Instant::now(), x, y));
                if let Some(&(_, i)) = self.side_rows.iter().find(|(r, _)| inside(*r)) {
                    self.focus = Pane::Side;
                    self.side_cursor = i;
                    if let Some(t) = self.targets.get(i) {
                        let p = t.path.clone();
                        self.open_target(p, false);
                    }
                } else if let Some(t) = self.tiles.iter().rev().find(|t| inside(t.area) && !t.node.other).cloned() {
                    self.focus = Pane::Map;
                    if double && t.node.is_dir {
                        self.go(t.node.path);
                    } else {
                        self.select(t.node.path);
                    }
                } else if inside(self.list_area) {
                    self.focus = Pane::List;
                    let i = self.list_offset + (y - self.list_area.y) as usize;
                    if i < self.rows.len() {
                        self.list_cursor = i;
                        // The checkbox column toggles; elsewhere selects.
                        let depth = match &self.rows[i] {
                            Row::Group { depth, .. } | Row::Item { depth, .. } => *depth,
                        };
                        let box_x = self.list_area.x + 2 + depth as u16 * 2 + if matches!(self.rows[i], Row::Group { .. }) { 2 } else { 0 };
                        if x >= box_x && x < box_x + 3 {
                            self.toggle_check(i);
                        } else if double {
                            if let Some(Row::Group { path, .. }) = self.rows.get(i).cloned() {
                                self.go(path);
                            }
                        } else if let Some(r) = self.rows.get(i).cloned() {
                            self.select(r.path().to_path_buf());
                        }
                    }
                }
            }
            MouseEventKind::Moved => {
                let h = self.tiles.iter().rev().find(|t| inside(t.area) && !t.node.other).map(|t| t.node.path.clone());
                self.hover = h;
            }
            MouseEventKind::ScrollDown if inside(self.list_area) => {
                self.list_cursor = (self.list_cursor + 3).min(self.rows.len().saturating_sub(1));
            }
            MouseEventKind::ScrollUp if inside(self.list_area) => {
                self.list_cursor = self.list_cursor.saturating_sub(3);
            }
            _ => {}
        }
    }

    // ---------- derived data for drawing ----------

    /// Left pane entries: home, volumes, folders scanned before.
    pub fn build_targets(&mut self) {
        let mut out = Vec::new();
        let saved = |root: &Path| {
            self.indexes.iter().find(|s| s.root == root).map(|s| format!("indexed {} · {}", freedom::index::ago(s.saved_at), freedom::model::bytes(s.size)))
        };
        let mut shown = Vec::new();
        if let Some(h) = &self.home {
            out.push(Target { name: "home".into(), path: h.clone(), meta: saved(h).unwrap_or_else(|| "not scanned yet".into()), usage: None });
            shown.push(h.clone());
        }
        for v in &self.volumes {
            let p = PathBuf::from(&v.mount);
            let frac = if v.total > 0 { v.used() as f32 / v.total as f32 } else { 0.0 };
            let name = if v.name.is_empty() { v.mount.clone() } else { v.name.to_lowercase() };
            out.push(Target { name, path: p.clone(), meta: format!("{} free of {}", freedom::model::bytes(v.available), freedom::model::bytes(v.total)), usage: Some(frac) });
            shown.push(p);
        }
        for s in self.indexes.iter().filter(|s| !shown.contains(&s.root)).take(6) {
            let name = s.root.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| s.root.display().to_string());
            out.push(Target { name, path: s.root.clone(), meta: format!("indexed {} · {}", freedom::index::ago(s.saved_at), freedom::model::bytes(s.size)), usage: None });
        }
        self.side_cursor = self.side_cursor.min(out.len().saturating_sub(1));
        self.targets = out;
    }

    /// The right pane as rows: nested by folder (mirroring the map) or flat.
    pub fn build_rows(&mut self) {
        let entries = self.entries();
        let rows = if !self.grouped {
            entries.iter().map(|e| Row::Item { entry: e.clone(), base: self.cur.clone(), depth: 0 }).collect()
        } else {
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
            let mut out = Vec::new();
            flatten(&root, 0, &self.cur, &order, &self.collapsed, &mut out);
            out
        };
        self.rows = rows;
        self.list_cursor = self.list_cursor.min(self.rows.len().saturating_sub(1));
    }
}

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

fn flatten(node: &LNode, depth: usize, cur: &Path, order: &[PathBuf], collapsed: &HashSet<PathBuf>, out: &mut Vec<Row>) {
    enum It<'a> {
        Dir(&'a LNode),
        Row(&'a Entry),
    }
    let mut items: Vec<(u64, It)> = node.dirs.iter().map(|d| (d.total, It::Dir(d))).collect();
    items.extend(node.items.iter().map(|e| (e.size, It::Row(e))));
    if depth > 0 {
        items.sort_by_key(|(s, _)| std::cmp::Reverse(*s));
    } else {
        // Top level follows the map's order.
        items.sort_by_key(|(s, it)| {
            let p = match it {
                It::Dir(d) => &d.path,
                It::Row(e) => &e.path,
            };
            let top = p.strip_prefix(cur).ok().and_then(|r| r.components().next()).map(|c| cur.join(c));
            (top.and_then(|t| order.iter().position(|o| *o == t)).unwrap_or(usize::MAX), std::cmp::Reverse(*s))
        });
    }
    for (_, it) in items {
        match it {
            It::Row(e) => out.push(Row::Item { entry: e.clone(), base: node.path.clone(), depth }),
            It::Dir(d) => {
                out.push(Row::Group { path: d.path.clone(), name: d.name.clone(), count: d.count, total: d.total, depth, paths: d.all_paths() });
                if !collapsed.contains(&d.path) {
                    flatten(d, depth + 1, cur, order, collapsed, out);
                }
            }
        }
    }
}

fn expand_home(s: &str, home: Option<&Path>) -> PathBuf {
    match (s.strip_prefix("~"), home) {
        (Some(rest), Some(h)) => h.join(rest.trim_start_matches('/')),
        _ => PathBuf::from(s),
    }
}

/// The full path of a folder the user typed, so its saved index does not
/// depend on where the app was started.
pub fn resolve(p: PathBuf) -> PathBuf {
    let full = if cfg!(windows) { std::path::absolute(&p) } else { p.canonicalize() };
    full.unwrap_or(p)
}

/// Show a path in the system file manager.
fn reveal(p: &Path) {
    let _ = if cfg!(target_os = "macos") {
        std::process::Command::new("open").arg("-R").arg(p).spawn()
    } else if cfg!(windows) {
        std::process::Command::new("explorer").arg(format!("/select,{}", p.display())).spawn()
    } else {
        std::process::Command::new("xdg-open").arg(p.parent().unwrap_or(p)).spawn()
    };
}
